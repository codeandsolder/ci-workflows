//! Checkout-relative filesystem identity and workflow discovery using standard WASI filesystem calls.
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    File,
    Directory,
    Missing,
    Other,
}

#[derive(Debug)]
pub struct Resolved {
    pub path: PathBuf,
    pub kind: Kind,
}

fn lookup(root: &Path, candidate: &Path) -> Option<Resolved> {
    use std::{fs, path::Component};

    let relative = candidate.strip_prefix(root).ok()?;
    let mut current = root.to_owned();
    let mut pending: Vec<_> = relative
        .components()
        .map(|component| component.as_os_str().to_owned())
        .rev()
        .collect();
    let mut links = 0;
    while let Some(part) = pending.pop() {
        match Path::new(&part).components().next()? {
            Component::CurDir => (),
            Component::ParentDir => {
                if current == root || !current.pop() {
                    return None;
                }
            }
            Component::Normal(name) => {
                let next = current.join(name);
                if let Ok(target) = fs::read_link(&next) {
                    links += 1;
                    if links > 40 {
                        return None;
                    }
                    let target = if target.is_absolute() {
                        root.clone_into(&mut current);
                        target.strip_prefix(root).ok()?.to_owned()
                    } else {
                        target
                    };
                    pending.extend(target.components().rev().map(|c| c.as_os_str().to_owned()));
                } else {
                    if fs::symlink_metadata(&next)
                        .is_ok_and(|metadata| metadata.file_type().is_symlink())
                    {
                        return None;
                    }
                    current = next;
                }
            }
            _ => return None,
        }
    }
    let kind = match current.metadata() {
        Ok(metadata) if metadata.is_file() => Kind::File,
        Ok(metadata) if metadata.is_dir() => Kind::Directory,
        Ok(_) => Kind::Other,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Kind::Missing,
        Err(_) => return None,
    };
    Some(Resolved {
        path: current,
        kind,
    })
}

pub fn resolve(root: &Path, cwd: Option<&Path>, value: &str) -> Option<Resolved> {
    let path = Path::new(value);
    let candidate = if path.is_absolute() {
        path.to_owned()
    } else {
        cwd?.join(path)
    };
    lookup(root, &candidate)
}

pub fn workflow_paths(root: &Path) -> Result<Vec<PathBuf>, Box<dyn std::error::Error>> {
    let directory = root.join(".github/workflows");
    let relative = ".github/workflows";
    let resolved =
        resolve(root, Some(root), relative).ok_or("workflow directory escapes the checkout")?;
    if resolved.kind != Kind::Directory {
        return Ok(Vec::new());
    }
    let mut paths = Vec::new();
    for entry in std::fs::read_dir(resolved.path)? {
        let entry = entry?;
        let path = directory.join(entry.file_name());
        if !matches!(
            path.extension().and_then(|ext| ext.to_str()),
            Some("yml" | "yaml")
        ) {
            continue;
        }
        let name = path.to_str().ok_or("workflow path is not UTF-8")?;
        let item = resolve(root, Some(root), name)
            .ok_or_else(|| format!("workflow path escapes the checkout: {name}"))?;
        if item.kind == Kind::File {
            paths.push(path);
        }
    }
    paths.sort_unstable();
    Ok(paths)
}

#[cfg(all(test, unix))]
mod native_tests {
    use super::*;
    use crate::test_fixture::Fixture;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn workflows_are_sorted_and_non_yaml_files_are_ignored()
    -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::create()?;
        let root = fixture.root();
        assert_eq!(workflow_paths(root)?, [] as [PathBuf; 0]);
        let z = fixture.write(".github/workflows/z.yml", "jobs: {}")?;
        let a = fixture.write(".github/workflows/a.yaml", "jobs: {}")?;
        fixture.write(".github/workflows/ignored", "")?;
        assert_eq!(workflow_paths(root)?, [a, z]);
        Ok(())
    }

    #[test]
    fn symlinks_are_followed_before_parent_traversal_and_escapes_fail_closed()
    -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::create()?;
        let outside = Fixture::create()?;
        let root = fixture.root();
        let script = fixture.write("scripts/build.sh", "")?;
        fs::create_dir(root.join("scripts/inner"))?;
        symlink("scripts/inner", root.join("link"))?;
        symlink(outside.root(), root.join("escape"))?;
        symlink("cycle", root.join("cycle"))?;
        assert_eq!(
            resolve(root, Some(root), "link/../build.sh").map(|entry| entry.path),
            Some(script)
        );
        assert!(resolve(root, Some(root), "escape").is_none());
        assert!(resolve(root, Some(root), "cycle").is_none());
        fixture.write(".github/workflows/valid.yml", "jobs: {}")?;
        let external = outside.write("external.yml", "jobs: {}")?;
        symlink(external, root.join(".github/workflows/escape.yml"))?;
        assert!(workflow_paths(root).is_err());
        Ok(())
    }
}

/// Canonical repository-relative directory, with no traversal out of the checkout.
pub fn relative_directory(root: &Path, value: &str) -> Result<String, Box<dyn std::error::Error>> {
    if value.is_empty()
        || Path::new(value).is_absolute()
        || value.contains(['\0', '\r', '\n', '\\'])
        || value.split('/').any(|part| part == "..")
    {
        return Err("Directory must be repository-relative".into());
    }
    let dir = resolve(root, Some(root), value)
        .filter(|entry| entry.kind == Kind::Directory)
        .ok_or("Directory escapes checkout or does not exist")?;
    let relative = dir
        .path
        .strip_prefix(root)?
        .to_str()
        .ok_or("Non-UTF8 directory")?;
    Ok(if relative.is_empty() {
        ".".into()
    } else {
        relative.to_owned()
    })
}
