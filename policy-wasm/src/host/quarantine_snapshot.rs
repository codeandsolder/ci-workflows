//! Gather the exact baseline tree and tracked candidate files.
use super::{Result, checked, git_read::Checkout};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Component, Path, PathBuf},
    process::Command,
};

#[derive(Serialize)]
pub struct Snapshot {
    selector: String,
    before: BTreeMap<String, String>,
    after: BTreeMap<String, String>,
    removed_manifests: BTreeMap<String, RemovedManifest>,
}
#[derive(Serialize)]
struct RemovedManifest {
    manifest: String,
    workspace_lock: Option<String>,
    members: Vec<String>,
}
fn normalize(selector: &str) -> Result<String> {
    if selector == "auto" {
        return Ok(selector.into());
    }
    if selector.contains(['\\', '\0']) {
        return Err("lockfile must be repository-relative".into());
    }
    let mut path = PathBuf::new();
    for component in Path::new(selector).components() {
        match component {
            Component::Normal(part) => path.push(part),
            Component::CurDir => (),
            Component::ParentDir if path.pop() => (),
            _ => return Err("lockfile must be repository-relative".into()),
        }
    }
    path.to_str()
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "lockfile must be repository-relative".into())
}
fn regular(root: &Path, file: &str) -> Result<Option<PathBuf>> {
    let path = root.join(file);
    match fs::symlink_metadata(&path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(format!("Refusing symlinked lockfile or manifest: {file}").into());
        }
        Ok(meta) if !meta.is_file() => return Ok(None),
        Ok(_) => (),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error.into()),
    }
    if path.canonicalize()? != path {
        return Err(format!("Lockfile path escapes or aliases checkout: {file}").into());
    }
    Ok(Some(path))
}
fn relative(root: &Path, path: &str) -> Option<String> {
    Path::new(path)
        .canonicalize()
        .ok()?
        .strip_prefix(root)
        .ok()?
        .to_str()
        .map(str::to_owned)
}
fn removed_manifest(root: &Path, file: &str) -> Result<Option<RemovedManifest>> {
    let manifest = Path::new(file)
        .with_file_name("Cargo.toml")
        .to_str()
        .ok_or("Non-UTF8 manifest")?
        .to_owned();
    let Some(full) = regular(root, &manifest)? else {
        return Ok(None);
    };
    let mut result = RemovedManifest {
        manifest,
        workspace_lock: None,
        members: Vec::new(),
    };
    let metadata = (|| -> Result<Value> {
        Ok(serde_json::from_str(&checked(
            "cargo metadata",
            Command::new("cargo")
                .args(["metadata", "--manifest-path"])
                .arg(full)
                .args([
                    "--format-version",
                    "1",
                    "--no-deps",
                    "--offline",
                    "--locked",
                ])
                .current_dir(root)
                .output()?,
        )?)?)
    })();
    // Metadata failure cannot establish a valid workspace consolidation.
    if let Ok(metadata) = metadata {
        result.workspace_lock = metadata["workspace_root"]
            .as_str()
            .and_then(|path| relative(root, path))
            .map(|dir| {
                if dir.is_empty() {
                    "Cargo.lock".into()
                } else {
                    format!("{dir}/Cargo.lock")
                }
            });
        if let (Some(members), Some(packages)) = (
            metadata["workspace_members"].as_array(),
            metadata["packages"].as_array(),
        ) {
            result.members = packages
                .iter()
                .filter(|p| members.contains(&p["id"]))
                .filter_map(|p| relative(root, p["manifest_path"].as_str()?))
                .collect();
        }
    }
    Ok(Some(result))
}
pub fn gather(root: &Path, reference: &str, selector: &str) -> Result<Snapshot> {
    let selector = normalize(selector)?;
    let checkout = Checkout::open(root)?;
    let selected = |path: &str| {
        if selector == "auto" {
            Path::new(path)
                .file_name()
                .is_some_and(|name| name == "Cargo.lock")
        } else {
            path == selector
        }
    };
    let before = checkout.blobs(reference, selected)?;
    let mut tracked = checkout.tracked(selected)?;
    if selector != "auto" {
        tracked.entry(selector.clone()).or_default();
    }
    let mut after = BTreeMap::new();
    for (file, omitted) in tracked {
        if let Some(path) = regular(root, &file)? {
            after.insert(file, fs::read_to_string(path)?);
        } else if let Some(content) = omitted {
            after.insert(file, content);
        }
    }
    let mut removed_manifests = BTreeMap::new();
    if selector == "auto" {
        for file in before.keys().filter(|file| !after.contains_key(*file)) {
            if let Some(entry) = removed_manifest(root, file)? {
                removed_manifests.insert(file.clone(), entry);
            } else {
                let manifest = Path::new(file)
                    .with_file_name("Cargo.toml")
                    .to_str()
                    .ok_or("Non-UTF8 manifest")?
                    .to_owned();
                if checkout
                    .tracked(|path| path == manifest)?
                    .get(&manifest)
                    .is_some_and(Option::is_some)
                {
                    removed_manifests.insert(
                        file.clone(),
                        RemovedManifest {
                            manifest,
                            workspace_lock: None,
                            members: Vec::new(),
                        },
                    );
                }
            }
        }
    }
    Ok(Snapshot {
        selector,
        before,
        after,
        removed_manifests,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixture::Fixture;
    fn git(root: &Path, args: &[&str]) -> Result<String> {
        checked(
            "git fixture",
            Command::new("git").args(args).current_dir(root).output()?,
        )
    }
    fn init(f: &Fixture) -> Result<()> {
        git(f.root(), &["init", "-q", "-b", "main"])?;
        git(f.root(), &["config", "user.name", "Test"])?;
        git(f.root(), &["config", "user.email", "test@example.invalid"])?;
        git(f.root(), &["config", "commit.gpgsign", "false"])?;
        Ok(())
    }
    fn commit(f: &Fixture) -> Result<()> {
        git(f.root(), &["add", "-A"])?;
        git(f.root(), &["commit", "-qm", "baseline"])?;
        Ok(())
    }
    #[test]
    fn exact_tracked_union_and_alias_rejection() -> Result<()> {
        let f = Fixture::create()?;
        init(&f)?;
        f.write("a/Cargo.lock", "old")?;
        f.write("Cargo.lock", "root old")?;
        commit(&f)?;
        fs::remove_file(f.root().join("a/Cargo.lock"))?;
        f.write("b/Cargo.lock", "moved")?;
        f.write("Cargo.lock", "root new")?;
        git(f.root(), &["add", "-A"])?;
        f.write("untracked/Cargo.lock", "untracked")?;
        let s = gather(f.root(), "HEAD", "auto")?;
        assert_eq!(
            s.before.keys().map(String::as_str).collect::<Vec<_>>(),
            ["Cargo.lock", "a/Cargo.lock"]
        );
        assert_eq!(
            s.after.keys().map(String::as_str).collect::<Vec<_>>(),
            ["Cargo.lock", "b/Cargo.lock"]
        );
        assert_eq!(s.after["Cargo.lock"], "root new");
        assert!(gather(f.root(), "HEAD", "../outside").is_err());
        assert!(gather(f.root(), "does-not-exist", "auto").is_err());
        f.write("generated.lock", "explicit")?;
        assert_eq!(
            gather(f.root(), "HEAD", "generated.lock")?.after["generated.lock"],
            "explicit"
        );
        fs::remove_file(f.root().join("Cargo.lock"))?;
        std::os::unix::fs::symlink("b/Cargo.lock", f.root().join("Cargo.lock"))?;
        assert!(gather(f.root(), "HEAD", "Cargo.lock").is_err());
        assert!(gather(f.root(), "HEAD", "auto").is_err());
        Ok(())
    }
    #[test]
    fn sparse_index_preserves_excluded_tracked_lockfiles() -> Result<()> {
        let f = Fixture::create()?;
        init(&f)?;
        f.write("visible/Cargo.lock", "visible")?;
        f.write("hidden/nested/Cargo.lock", "hidden")?;
        commit(&f)?;
        git(
            f.root(),
            &[
                "sparse-checkout",
                "set",
                "--cone",
                "--sparse-index",
                "visible",
            ],
        )?;
        assert!(!f.root().join("hidden").exists());
        let s = gather(f.root(), "HEAD", "auto")?;
        assert_eq!(s.before, s.after);
        let s = gather(f.root(), "HEAD", "hidden/nested/Cargo.lock")?;
        assert_eq!(s.before, s.after);
        Ok(())
    }

    #[test]
    fn consolidation_requires_resolved_workspace_membership() -> Result<()> {
        let f = Fixture::create()?;
        init(&f)?;
        f.write(
            "member/Cargo.toml",
            "[package]\nname='fixture'\nversion='0.1.0'\nedition='2024'\n",
        )?;
        f.write("member/src/lib.rs", "")?;
        f.write(
            "member/Cargo.lock",
            "version = 4\n\n[[package]]\nname = \"fixture\"\nversion = \"0.1.0\"\n",
        )?;
        commit(&f)?;
        fs::remove_file(f.root().join("member/Cargo.lock"))?;
        let s = gather(f.root(), "HEAD", "auto")?;
        assert!(s.removed_manifests.contains_key("member/Cargo.lock"));
        f.write(
            "Cargo.toml",
            "[workspace]\nmembers=['member']\nresolver='3'\n",
        )?;
        f.write(
            "Cargo.lock",
            "version = 4\n\n[[package]]\nname = \"fixture\"\nversion = \"0.1.0\"\n",
        )?;
        git(f.root(), &["add", "-A"])?;
        let s = gather(f.root(), "HEAD", "auto")?;
        let m = &s.removed_manifests["member/Cargo.lock"];
        assert_eq!(m.workspace_lock.as_deref(), Some("Cargo.lock"));
        assert_eq!(m.members, ["member/Cargo.toml"]);
        git(f.root(), &["rm", "--cached", "Cargo.lock"])?;
        let s = gather(f.root(), "HEAD", "auto")?;
        assert!(!s.after.contains_key("Cargo.lock"));
        Ok(())
    }
}
