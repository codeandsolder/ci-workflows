//! Validate test and lint scope declarations without executing Cargo.
use crate::{
    suite_types::{PlainScope, StrictScope},
    workspace::{Kind, resolve},
};
use serde::Deserialize;
use std::{collections::BTreeSet, error::Error, io, path::Path};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn dot() -> String {
    ".".into()
}
const fn yes() -> bool {
    true
}
fn strict_defaults() -> Vec<String> {
    ["--locked", "--workspace", "--all-targets"]
        .map(str::to_owned)
        .to_vec()
}
fn plain_defaults() -> Vec<String> {
    ["--workspace", "--locked"].map(str::to_owned).to_vec()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct StrictInput {
    name: String,
    #[serde(default = "dot")]
    directory: String,
    #[serde(default = "strict_defaults")]
    cargo: Vec<String>,
    #[serde(default)]
    allow_test_panics: bool,
    #[serde(default = "yes")]
    dependency_quality: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct PlainInput {
    name: String,
    #[serde(default = "dot")]
    directory: String,
    #[serde(default = "plain_defaults")]
    cargo: Vec<String>,
    #[serde(default)]
    ignored_filter: String,
    #[serde(default)]
    doctests: Option<Vec<String>>,
}

fn name<'a>(names: &mut BTreeSet<&'a str>, value: &'a str) -> Result<()> {
    if value.is_empty()
        || value.len() > 64
        || !value.as_bytes()[0].is_ascii_alphanumeric()
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        || !names.insert(value)
    {
        return Err("Suite names must be unique filesystem-safe identifiers".into());
    }
    Ok(())
}

fn directory(root: &Path, value: &str) -> Result<String> {
    if value.is_empty()
        || Path::new(value).is_absolute()
        || value.contains(['\0', '\r', '\n', '\\'])
        || value.split('/').any(|part| part == "..")
    {
        return Err("Suite directory must be repository-relative".into());
    }
    let dir = resolve(root, Some(root), value)
        .filter(|entry| entry.kind == Kind::Directory)
        .ok_or("Suite directory escapes checkout or does not exist")?;
    let manifest = resolve(root, Some(&dir.path), "Cargo.toml")
        .filter(|entry| entry.kind == Kind::File)
        .ok_or("Suite needs a Cargo.toml inside the checkout")?;
    // Cargo needs the manifest in the selected workspace, not a symlink
    // redirecting to a different project.
    if manifest.path != dir.path.join("Cargo.toml") {
        return Err("Suite manifest must belong to its selected directory".into());
    }
    let relative = dir
        .path
        .strip_prefix(root)?
        .to_str()
        .ok_or("Non-UTF8 suite directory")?;
    Ok(if relative.is_empty() {
        dot()
    } else {
        relative.to_owned()
    })
}

fn valid_argument(value: &str) -> bool {
    !value.is_empty() && !value.contains(['\0', '\r', '\n'])
}

fn selectors(values: &[String]) -> Result<()> {
    const FLAGS: &[&str] = &[
        "--workspace",
        "--locked",
        "--offline",
        "--frozen",
        "--all-targets",
        "--all-features",
        "--no-default-features",
        "--lib",
        "--bins",
        "--examples",
        "--tests",
        "--benches",
        "--keep-going",
    ];
    const VALUED: &[&str] = &[
        "-p",
        "--package",
        "--exclude",
        "--features",
        "--target",
        "--config",
        "--bin",
        "--example",
        "--test",
        "--bench",
    ];
    if values.is_empty() || values.iter().any(|arg| !valid_argument(arg)) {
        return Err("Plain suite selectors must be nonempty Cargo argument strings".into());
    }
    let mut args = values.iter();
    while let Some(arg) = args.next() {
        if FLAGS.contains(&arg.as_str()) {
            continue;
        }
        let (key, inline) = arg
            .split_once('=')
            .map_or((arg.as_str(), None), |(key, value)| (key, Some(value)));
        if !VALUED.contains(&key) {
            return Err(format!("Unsupported plain suite selector: {arg}").into());
        }
        let value = inline
            .or_else(|| args.next().map(String::as_str))
            .filter(|value| !value.is_empty() && !value.starts_with('-'))
            .ok_or_else(|| format!("Missing selector value: {key}"))?;
        if !valid_argument(value) {
            return Err("Invalid selector value".into());
        }
    }
    if !values
        .iter()
        .any(|value| matches!(value.as_str(), "--locked" | "--frozen"))
    {
        return Err("Plain suites require locked Cargo resolution".into());
    }
    Ok(())
}

fn strict(root: &Path, inputs: &[StrictInput]) -> Result<Vec<StrictScope>> {
    if inputs.is_empty() {
        return Err("strict-suites must be a nonempty array".into());
    }
    let mut names = BTreeSet::new();
    inputs
        .iter()
        .map(|input| {
            name(&mut names, &input.name)?;
            if input.cargo.is_empty()
                || input
                    .cargo
                    .iter()
                    .any(|arg| !valid_argument(arg) || arg.chars().any(char::is_whitespace))
            {
                return Err("Strict selectors must be nonempty single-token strings".into());
            }
            Ok(StrictScope {
                name: input.name.clone(),
                directory: directory(root, &input.directory)?,
                cargo: input.cargo.clone(),
                panics: input.allow_test_panics,
                dependency_quality: input.dependency_quality,
            })
        })
        .collect()
}

fn plain(root: &Path, inputs: &[PlainInput]) -> Result<Vec<PlainScope>> {
    if inputs.is_empty() {
        return Err("plain-test-suites must be a nonempty array".into());
    }
    let mut names = BTreeSet::new();
    inputs
        .iter()
        .map(|input| {
            name(&mut names, &input.name)?;
            selectors(&input.cargo)?;
            if let Some(doc) = &input.doctests {
                selectors(doc)?;
            }
            if input.ignored_filter.contains(['\0', '\r', '\n']) {
                return Err("Invalid ignored test filter".into());
            }
            Ok(PlainScope {
                name: input.name.clone(),
                directory: directory(root, &input.directory)?,
                cargo: input.cargo.clone(),
                ignored: input.ignored_filter.clone(),
                doctests: input.doctests.clone().unwrap_or_default(),
            })
        })
        .collect()
}

pub fn execute(root: &Path, policy: &str) -> Result<()> {
    match policy {
        "strict-suite-plan" => {
            let inputs: Vec<StrictInput> = serde_json::from_reader(io::stdin().lock())?;
            serde_json::to_writer(io::stdout().lock(), &strict(root, &inputs)?)?;
        }
        "plain-suite-plan" => {
            let inputs: Vec<PlainInput> = serde_json::from_reader(io::stdin().lock())?;
            serde_json::to_writer(io::stdout().lock(), &plain(root, &inputs)?)?;
        }
        _ => return Err("Unknown suite planner".into()),
    }
    Ok(())
}

#[cfg(all(test, not(target_os = "wasi")))]
mod tests {
    use super::*;
    use crate::test_fixture::Fixture;

    #[test]
    fn exact_selectors_and_checkout_identity() -> Result<()> {
        let f = Fixture::create()?;
        f.write("Cargo.toml", "[workspace]")?;
        f.write("nested/Cargo.toml", "[workspace]")?;
        std::os::unix::fs::symlink("nested", f.root().join("alias"))?;
        let inputs = serde_json::from_str::<Vec<PlainInput>>(
            r#"[{"name":"native","directory":"alias","cargo":["--locked","--config","target.runner=reference runner"],"ignored-filter":"binary(=reference)","doctests":["--frozen"]}]"#,
        )?;
        let result = plain(f.root(), &inputs)?;
        assert_eq!(result[0].directory, "nested");
        assert_eq!(result[0].cargo, inputs[0].cargo);
        assert_eq!(result[0].ignored, "binary(=reference)");
        assert_eq!(result[0].doctests, ["--frozen"]);
        let inputs = serde_json::from_str::<Vec<StrictInput>>(
            r#"[{"name":"native","directory":"alias"},{"name":"wasm","directory":"nested","cargo":["--locked","--target","wasm32-wasip1"],"allow-test-panics":true,"dependency-quality":false}]"#,
        )?;
        let result = strict(f.root(), &inputs)?;
        assert_eq!(result[0].directory, result[1].directory);
        assert_eq!(
            result[0].cargo,
            ["--locked", "--workspace", "--all-targets"]
        );
        assert_eq!(result[1].cargo, inputs[1].cargo);
        assert!(result[1].panics);
        assert!(!result[1].dependency_quality);
        Ok(())
    }

    #[test]
    fn reject_invalid_suite_shapes_paths_and_selectors() -> Result<()> {
        let f = Fixture::create()?;
        f.write("Cargo.toml", "[workspace]")?;
        std::os::unix::fs::symlink("/tmp", f.root().join("escape"))?;
        for source in [
            "[]",
            r#"[{"name":"x"},{"name":"x"}]"#,
            r#"[{"name":"../escape"}]"#,
            r#"[{"name":"x","directory":"../"}]"#,
            r#"[{"name":"x","directory":"escape"}]"#,
            r#"[{"name":"x","directory":"nonexistent"}]"#,
            r#"[{"name":"x","unknown":true}]"#,
            r#"[{"name":"x","cargo":["--locked","--target-dir","/tmp"]}]"#,
            r#"[{"name":"x","cargo":["--locked","--features"]}]"#,
            r#"[{"name":"x","cargo":["--workspace"]}]"#,
            r#"[{"name":"x","cargo":["--locked","--"]}]"#,
            r#"[{"name":"x","doctests":["--workspace"]}]"#,
        ] {
            assert!(
                serde_json::from_str::<Vec<PlainInput>>(source).map_or(true, |value| plain(
                    f.root(),
                    &value
                )
                .is_err()),
                "{source}"
            );
        }
        for source in [
            r#"[{"name":"x","cargo":["--features a b"]}]"#,
            r#"[{"name":"x","dependency-quality":"false"}]"#,
            r#"[{"name":"x","directory":"escape"}]"#,
        ] {
            assert!(
                serde_json::from_str::<Vec<StrictInput>>(source).map_or(true, |value| strict(
                    f.root(),
                    &value
                )
                .is_err()),
                "{source}"
            );
        }
        Ok(())
    }
}
