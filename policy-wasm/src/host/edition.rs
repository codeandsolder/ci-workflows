//! Repository-wide Rust edition policy, independent of Cargo's selected build scopes.
use super::{Result, git_read::Checkout};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    fs,
    path::{Component, Path, PathBuf},
};
use toml::Value;

const EXCEPTIONS: &str = ".github/rust-edition-exceptions.toml";
const REQUIRED: &str = "2024";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Exception {
    edition: String,
    reason: String,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Exceptions {
    #[serde(default)]
    manifest: BTreeMap<String, Exception>,
}

fn is_manifest(path: &str) -> bool {
    Path::new(path)
        .file_name()
        .is_some_and(|name| name == "Cargo.toml")
}

// Git tracks the exact candidate file set, including sparse-checkout entries,
// not injected provider checkouts or generated files in target directories.
fn tracked(root: &Path) -> Result<BTreeMap<String, String>> {
    let mut files = BTreeMap::new();
    for (name, omitted) in Checkout::open(root)?.tracked(|p| is_manifest(p) || p == EXCEPTIONS)? {
        let path = root.join(&name);
        let content = match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() && path.canonicalize()?.starts_with(root) => {
                fs::read_to_string(path)?
            }
            Ok(_) => return Err(format!("Not a regular checkout file: {name}").into()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                omitted.ok_or_else(|| format!("Tracked policy input is missing: {name}"))?
            }
            Err(error) => return Err(error.into()),
        };
        files.insert(name, content);
    }
    Ok(files)
}

fn normalize(path: &Path) -> Result<String> {
    let mut relative = PathBuf::new();
    for part in path.components() {
        match part {
            Component::Normal(name) => relative.push(name),
            Component::CurDir => (),
            Component::ParentDir if relative.pop() => (),
            _ => return Err(format!("Workspace path escapes checkout: {}", path.display()).into()),
        }
    }
    Ok(relative
        .to_str()
        .ok_or("Non-UTF8 workspace path")?
        .to_owned())
}

fn workspace_edition(
    path: &str,
    package: &Value,
    manifests: &BTreeMap<String, Value>,
) -> Result<String> {
    let directory = Path::new(path)
        .parent()
        .ok_or("Missing manifest directory")?;
    let workspace = if let Some(explicit) = package.get("workspace") {
        let explicit = explicit
            .as_str()
            .ok_or("package.workspace must be a path")?;
        let key = normalize(&directory.join(explicit).join("Cargo.toml"))?;
        manifests.get(&key).and_then(|m| m.get("workspace"))
    } else {
        directory.ancestors().find_map(|dir| {
            let key = dir.join("Cargo.toml");
            manifests.get(key.to_str()?)?.get("workspace")
        })
    };
    workspace
        .and_then(|w| w.get("package"))
        .and_then(|p| p.get("edition"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| {
            "edition.workspace = true without a tracked workspace.package.edition".into()
        })
}

fn effective_edition(
    path: &str,
    package: &Value,
    manifests: &BTreeMap<String, Value>,
) -> Result<String> {
    match package.get("edition") {
        None => Ok("2015".into()), // Cargo's default, not the current workspace edition.
        Some(Value::String(edition)) => Ok(edition.clone()),
        Some(Value::Table(table))
            if table.len() == 1
                && table.get("workspace").and_then(Value::as_bool) == Some(true) =>
        {
            workspace_edition(path, package, manifests)
        }
        Some(_) => Err("Invalid package.edition".into()),
    }
}

fn check(files: &BTreeMap<String, String>) -> Result<usize> {
    let mut exceptions: Exceptions = files
        .get(EXCEPTIONS)
        .map(|s| toml::from_str(s))
        .transpose()?
        .unwrap_or_default();
    for (path, entry) in &exceptions.manifest {
        if !is_manifest(path)
            || normalize(Path::new(path))? != *path
            || !matches!(entry.edition.as_str(), "2015" | "2018" | "2021")
            || entry.reason.trim().is_empty()
        {
            return Err(format!("Invalid edition exception for {path}: expected exact Cargo.toml path, older edition and nonempty reason").into());
        }
    }

    let mut manifests = BTreeMap::new();
    let mut failures = Vec::new();
    for (path, source) in files.iter().filter(|(p, _)| is_manifest(p)) {
        match toml::from_str::<Value>(source) {
            Ok(manifest) => {
                manifests.insert(path.clone(), manifest);
            }
            Err(error) => failures.push(format!("{path}: invalid Cargo manifest: {error}")),
        }
    }

    let mut count = 0;
    for (path, manifest) in &manifests {
        if manifest.get("workspace").is_some_and(|w| !w.is_table()) {
            failures.push(format!("{path}: invalid workspace table"));
        }
        let Some(package) = manifest.get("package") else {
            if manifest.get("workspace").is_none() {
                failures.push(format!("{path}: missing package or workspace table"));
            }
            continue;
        };
        if !package.is_table() {
            failures.push(format!("{path}: invalid package table"));
            continue;
        }
        count += 1;
        match effective_edition(path, package, &manifests) {
            Ok(edition) if edition == REQUIRED => (),
            Ok(edition) => match exceptions.manifest.get(path) {
                Some(entry) if entry.edition == edition => {
                    println!(
                        "Edition fixture exception: {path} ({edition}): {}",
                        entry.reason
                    );
                    exceptions.manifest.remove(path);
                }
                _ => failures.push(format!(
                    "{path}: effective Rust edition {edition}; required {REQUIRED}"
                )),
            },
            Err(error) => failures.push(format!("{path}: {error}")),
        }
    }
    for path in exceptions.manifest.keys() {
        failures.push(format!(
            "{path}: unused or edition-mismatched exception; remove or correct it"
        ));
    }
    if !failures.is_empty() {
        return Err(format!("Rust edition policy failed:\n{}", failures.join("\n")).into());
    }
    Ok(count)
}

pub fn run(root: &Path) -> Result<()> {
    let count = check(&tracked(root)?)?;
    println!(
        "Rust edition policy passed: {count} tracked packages (edition {REQUIRED} or explicit historical fixture)"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixture::Fixture;
    use std::process::Command;

    fn rejection(result: Result<usize>) -> Result<String> {
        match result {
            Err(error) => Ok(error.to_string()),
            Ok(count) => {
                Err(format!("expected edition rejection, accepted {count} packages").into())
            }
        }
    }

    fn package(edition: &str) -> String {
        format!("[package]\nname = 'fixture'\nversion = '0.1.0'\n{edition}\n")
    }

    fn git(root: &Path, args: &[&str]) -> Result<()> {
        let output = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .output()?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).into_owned().into());
        }
        Ok(())
    }

    #[test]
    fn checks_standalone_nested_and_inherited_packages_without_building() -> Result<()> {
        let fixture = Fixture::create()?;
        let root = fixture.root();
        git(root, &["init", "-q"])?;
        fixture.write(
            "Cargo.toml",
            "[workspace]\n[workspace.package]\nedition = '2024'\n",
        )?;
        fixture.write("member/Cargo.toml", &package("edition.workspace = true"))?;
        fixture.write("independent/Cargo.toml", &package("edition = '2024'"))?;
        fixture.write(
            "elsewhere/Cargo.toml",
            &package("edition.workspace = true\nworkspace = '../'"),
        )?;
        fixture.write(
            "nested/Cargo.toml",
            "[workspace]\n[workspace.package]\nedition = '2024'\n",
        )?;
        fixture.write(
            "nested/member/Cargo.toml",
            &package("edition.workspace = true"),
        )?;
        git(root, &["add", "."])?;
        fixture.write(".ci-workflows/Cargo.toml", &package("edition = '2018'"))?;
        fixture.write("target/generated/Cargo.toml", &package(""))?;
        assert_eq!(check(&tracked(root)?)?, 4);
        fixture.write(
            "nested/Cargo.toml",
            "[workspace]\n[workspace.package]\nedition = '2021'\n",
        )?;
        fixture.write("independent/Cargo.toml", &package(""))?;
        let error = rejection(check(&tracked(root)?))?;
        assert!(error.contains("nested/member/Cargo.toml: effective Rust edition 2021"));
        assert!(error.contains("independent/Cargo.toml: effective Rust edition 2015"));
        assert!(!error.contains("member/Cargo.toml: effective Rust edition 2015"));
        Ok(())
    }

    #[test]
    fn exceptions_are_exact_edition_bound_and_cannot_mask_new_crates() -> Result<()> {
        let fixture = Fixture::create()?;
        let root = fixture.root();
        git(root, &["init", "-q"])?;
        fixture.write("tests/old/Cargo.toml", &package("edition = '2018'"))?;
        fixture.write(EXCEPTIONS, "[manifest.'tests/old/Cargo.toml']\nedition = '2018'\nreason = 'Tests old-edition input'\n")?;
        git(root, &["add", "."])?;
        assert_eq!(check(&tracked(root)?)?, 1);
        fixture.write("tests/new/Cargo.toml", &package("edition = '2018'"))?;
        git(root, &["add", "."])?;
        let error = rejection(check(&tracked(root)?))?;
        assert!(error.contains("tests/new/Cargo.toml: effective Rust edition 2018"));
        fixture.write("tests/new/Cargo.toml", &package("edition = '2024'"))?;
        fixture.write("tests/old/Cargo.toml", &package("edition = '2024'"))?;
        assert!(
            rejection(check(&tracked(root)?))?.contains("unused or edition-mismatched exception")
        );
        fixture.write("tests/old/Cargo.toml", &package("edition = '2021'"))?;
        assert!(rejection(check(&tracked(root)?))?.contains("effective Rust edition 2021"));
        Ok(())
    }

    #[test]
    fn omitted_sparse_manifest_is_still_checked() -> Result<()> {
        let fixture = Fixture::create()?;
        let root = fixture.root();
        git(root, &["init", "-q"])?;
        fixture.write("Cargo.toml", &package("edition = '2024'"))?;
        fixture.write("nested/Cargo.toml", &package("edition = '2021'"))?;
        git(root, &["add", "."])?;
        git(
            root,
            &[
                "-c",
                "user.name=CI",
                "-c",
                "user.email=ci@example.invalid",
                "-c",
                "core.hooksPath=/dev/null",
                "commit",
                "-qm",
                "fixture",
            ],
        )?;
        git(
            root,
            &["sparse-checkout", "set", "--no-cone", "/Cargo.toml"],
        )?;
        assert!(!root.join("nested/Cargo.toml").exists());
        assert!(
            rejection(check(&tracked(root)?))?
                .contains("nested/Cargo.toml: effective Rust edition 2021")
        );
        Ok(())
    }

    #[test]
    fn unresolved_and_invalid_manifest_fail_closed() -> Result<()> {
        let fixture = Fixture::create()?;
        let root = fixture.root();
        git(root, &["init", "-q"])?;
        fixture.write("Cargo.toml", &package("edition.workspace = true"))?;
        fixture.write("broken/Cargo.toml", "invalid TOML")?;
        git(root, &["add", "."])?;
        let error = rejection(check(&tracked(root)?))?;
        assert!(error.contains("without a tracked workspace.package.edition"));
        assert!(error.contains("broken/Cargo.toml: invalid Cargo manifest"));
        Ok(())
    }
}
