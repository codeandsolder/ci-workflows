//! Check immutable reference inputs in the actual caller checkout. Expand
//! path components with Gitoxide's glob matcher, including recursive **,
//! without shell interpolation or walking unrelated directory subtrees.
use super::Result;
use gix::{
    bstr::BStr,
    glob::{wildmatch, wildmatch::Mode},
};
use std::{collections::BTreeSet, fs, io, path::Path};

fn exists(
    root: &Path,
    path: &Path,
    parts: &[&str],
    ancestors: &mut BTreeSet<std::path::PathBuf>,
) -> Result<bool> {
    let resolved = match path.canonicalize() {
        Ok(path) => path,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(false);
        }
        Err(error) => return Err(error.into()),
    };
    if !resolved.starts_with(root) {
        return Ok(false);
    }
    let meta = resolved.metadata()?;
    let Some((part, rest)) = parts.split_first() else {
        return Ok(meta.is_file());
    };
    if *part == "**" && exists(root, path, rest, ancestors)? {
        return Ok(true);
    }
    if !meta.is_dir() {
        return Ok(false);
    }
    if !ancestors.insert(resolved.clone()) {
        return Ok(false);
    }
    let found = (|| -> Result<bool> {
        if !part.contains(['*', '?', '[', '\\']) {
            return exists(root, &path.join(part), rest, ancestors);
        }
        for item in fs::read_dir(path)? {
            let item = item?;
            let name = item.file_name();
            if name == ".git" {
                continue;
            }
            if *part == "**" {
                if exists(root, &item.path(), parts, ancestors)? {
                    return Ok(true);
                }
            } else if wildmatch(
                BStr::new(part.as_bytes()),
                BStr::new(name.as_encoded_bytes()),
                Mode::NO_MATCH_SLASH_LITERAL,
            ) && exists(root, &item.path(), rest, ancestors)?
            {
                return Ok(true);
            }
        }
        Ok(false)
    })();
    ancestors.remove(&resolved);
    found
}
fn validate(root: &Path, pattern: &str) -> Result<()> {
    if pattern.is_empty()
        || Path::new(pattern).is_absolute()
        || pattern.starts_with('!')
        || pattern.contains(['\0', '\r', '\n'])
        || pattern.as_bytes().get(1) == Some(&b':')
    {
        return Err("Expected one positive checkout-relative reference glob".into());
    }
    let parts: Vec<_> = pattern
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    if parts.is_empty() || parts.contains(&"..") {
        return Err("Reference glob escapes checkout".into());
    }
    if exists(root, root, &parts, &mut BTreeSet::new())? {
        Ok(())
    } else {
        Err("Reference cache glob must match repository files".into())
    }
}
pub fn run(root: &Path, args: &[String]) -> Result<()> {
    let [pattern] = args else {
        return Err("usage: ci-host reference-glob PATTERN".into());
    };
    validate(root, pattern)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixture::Fixture;
    #[test]
    fn exact_recursive_and_character_class_matches() -> Result<()> {
        let f = Fixture::create()?;
        let outside = Fixture::create()?;
        f.write("data/manifest.lock", "a")?;
        f.write("data/space dir/nested/input-1.json", "b")?;
        outside.write("secret.json", "not a checkout input")?;
        std::os::unix::fs::symlink(outside.root(), f.root().join("escape"))?;
        std::os::unix::fs::symlink(f.root(), f.root().join("cycle"))?;
        for valid in [
            "data/manifest.lock",
            "data/*.lock",
            "data/**/manifest.lock",
            "data/**/input-[12].json",
            "**/input-?.json",
            "data/**",
            "./data/*.lock",
        ] {
            validate(f.root(), valid)?;
        }
        for invalid in [
            "data/*.json",
            "../secret.json",
            "/etc/passwd",
            "escape/*.json",
            "**/secret.json",
            "data",
            "data/**/missing.json",
        ] {
            assert!(validate(f.root(), invalid).is_err(), "{invalid}");
        }
        Ok(())
    }
}
