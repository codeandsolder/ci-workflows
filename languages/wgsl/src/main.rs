use naga::valid::{Capabilities, ValidationFlags, Validator};
use serde::Deserialize;
use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path};
use std::process::ExitCode;

#[derive(Deserialize)]
struct Manifest {
    format: u32,
    wgsl: Vec<String>,
    wgsl_tracked: Vec<String>,
    wgsl_config_tracked: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Composition {
    format: u32,
    modules: Vec<Module>,
    negative_tests: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Module {
    name: String,
    sources: Vec<String>,
}

fn source_file(root: &Path, path: &str) -> Result<String, String> {
    let part = Path::new(path);
    if part.is_absolute()
        || !part
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
    {
        return Err(format!("unsafe WGSL manifest path: {path}"));
    }
    let joined = root.join(part);
    if !fs::symlink_metadata(&joined)
        .map_err(|error| format!("{path}: {error}"))?
        .is_file()
    {
        return Err(format!("WGSL input is not a regular file: {path}"));
    }
    let actual = joined
        .canonicalize()
        .map_err(|error| format!("{path}: {error}"))?;
    if !actual.starts_with(root) || !actual.is_file() {
        return Err(format!("WGSL source outside caller checkout: {path}"));
    }
    fs::read_to_string(actual).map_err(|error| format!("{path}: {error}"))
}

fn check_shader(source: &str) -> Result<(), String> {
    let module =
        naga::front::wgsl::parse_str(source).map_err(|error| error.emit_to_string(source))?;
    Validator::new(ValidationFlags::all(), Capabilities::all())
        .validate(&module)
        .map_err(|error| error.emit_to_string(source))?;
    Ok(())
}

fn validate(root: &Path, manifest: &Manifest) -> Result<usize, String> {
    if manifest.format != 1 {
        return Err("unsupported source inventory format".into());
    }
    let root = root
        .canonicalize()
        .map_err(|error| format!("invalid caller root: {error}"))?;
    let known = manifest.wgsl_tracked.iter().collect::<HashSet<_>>();
    let selected = manifest.wgsl.iter().collect::<HashSet<_>>();
    if known.len() != manifest.wgsl_tracked.len() || selected.len() != manifest.wgsl.len() {
        return Err("duplicated WGSL file in source inventory".into());
    }
    if !selected.is_subset(&known) {
        return Err("selected WGSL source is not tracked".into());
    }

    let config = if manifest.wgsl_config_tracked {
        let source = source_file(&root, ".github/wgsl-quality.json")?;
        let parsed: Composition =
            serde_json::from_str(&source).map_err(|error| error.to_string())?;
        if parsed.format != 1 {
            return Err("unsupported WGSL composition format".into());
        }
        parsed
    } else {
        Composition {
            format: 1,
            modules: Vec::new(),
            negative_tests: Vec::new(),
        }
    };

    let mut covered = HashSet::new();
    let mut failures = 0;
    let mut validated = 0;
    for group in config.modules {
        if group.name.is_empty() || group.sources.is_empty() {
            return Err("WGSL module needs a non-empty name and sources".into());
        }
        let check = group.sources.iter().any(|path| selected.contains(path));
        let mut source = String::new();
        for path in group.sources {
            if !known.contains(&path) {
                return Err(format!(
                    "{} references untracked WGSL file: {path}",
                    group.name
                ));
            }
            if check {
                source.push_str(&source_file(&root, &path)?);
            }
            covered.insert(path);
        }
        if !check {
            continue;
        }
        if let Err(error) = check_shader(&source) {
            failures += 1;
            eprintln!("WGSL module {}:\n{error}", group.name);
        } else {
            validated += 1;
        }
    }
    for path in config.negative_tests {
        if !known.contains(&path) || !covered.insert(path.clone()) {
            return Err(format!(
                "negative WGSL fixture must be tracked and not grouped: {path}"
            ));
        }
        if !selected.contains(&path) {
            continue;
        }
        let source = source_file(&root, &path)?;
        if check_shader(&source).is_ok() {
            failures += 1;
            eprintln!("{path}: expected invalid WGSL fixture unexpectedly validated");
        } else {
            println!("{path}: expected-invalid WGSL fixture rejected");
        }
    }
    for path in &manifest.wgsl {
        if !covered.contains(path) {
            let source = source_file(&root, path)?;
            if let Err(error) = check_shader(&source) {
                failures += 1;
                eprintln!("{path}:\n{error}");
            } else {
                validated += 1;
            }
        }
    }
    if failures > 0 {
        Err(format!("{failures} WGSL module(s) failed validation"))
    } else {
        Ok(validated)
    }
}

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let result = (|| {
        let root = args
            .next()
            .ok_or("usage: shared-ci-wgsl-quality ROOT MANIFEST")?;
        let manifest_path = args.next().ok_or("missing WGSL source manifest")?;
        if args.next().is_some() {
            return Err("unexpected WGSL validator argument".into());
        }
        let content = fs::read_to_string(manifest_path).map_err(|error| error.to_string())?;
        let manifest: Manifest =
            serde_json::from_str(&content).map_err(|error| error.to_string())?;
        let count = validate(Path::new(&root), &manifest)?;
        println!("Validated {count} WGSL shader module(s) with Naga 30.0.2");
        Ok::<(), String>(())
    })();
    if let Err(error) = result {
        eprintln!("{error}");
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_valid_compute_shader() {
        assert!(check_shader("@compute @workgroup_size(1) fn main() {}").is_ok());
    }

    #[test]
    fn rejects_invalid_shader_source() {
        assert!(check_shader("@compute fn main( {").is_err());
    }

    #[test]
    fn rejects_invalid_manifest_format() {
        let manifest = Manifest {
            format: 3,
            wgsl: Vec::new(),
            wgsl_tracked: Vec::new(),
            wgsl_config_tracked: false,
        };
        assert!(validate(Path::new("."), &manifest).is_err());
    }

    #[test]
    fn scoped_validation_uses_complete_touched_modules_only()
    -> Result<(), Box<dyn std::error::Error>> {
        struct Scratch(std::path::PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let path = std::env::temp_dir().join(format!("wgsl-scope-test-{}", std::process::id()));
        fs::create_dir(&path)?;
        let scratch = Scratch(path);
        let root = &scratch.0;
        fs::create_dir(root.join(".github"))?;
        fs::write(root.join("shared.wgsl"), "const BASE: u32 = 1u;\n")?;
        fs::write(
            root.join("changed.wgsl"),
            "@compute @workgroup_size(1) fn main() { let x = BASE; }",
        )?;
        fs::write(root.join("untouched.wgsl"), "not valid WGSL")?;
        fs::write(
            root.join(".github/wgsl-quality.json"),
            r#"{"format":1,"modules":[{"name":"complete","sources":["shared.wgsl","changed.wgsl"]}],"negative_tests":[]}"#,
        )?;
        let mut manifest = Manifest {
            format: 1,
            wgsl: vec!["changed.wgsl".into()],
            wgsl_tracked: vec![
                "shared.wgsl".into(),
                "changed.wgsl".into(),
                "untouched.wgsl".into(),
            ],
            wgsl_config_tracked: true,
        };
        assert_eq!(validate(root, &manifest)?, 1);
        // A touched module must validate its inherited fragment as well.
        fs::write(root.join("shared.wgsl"), "invalid inherited fragment")?;
        assert!(validate(root, &manifest).is_err());
        fs::write(root.join("shared.wgsl"), "const BASE: u32 = 1u;\n")?;
        // An upstream-only unrelated shader is excluded unless selected.
        manifest.wgsl.push("untouched.wgsl".into());
        assert!(validate(root, &manifest).is_err());
        manifest.wgsl.clear();
        assert_eq!(validate(root, &manifest)?, 0);
        // Deleting a referenced source must fail even with an empty selection.
        manifest.wgsl_tracked.retain(|path| path != "shared.wgsl");
        fs::remove_file(root.join("shared.wgsl"))?;
        assert!(validate(root, &manifest).is_err());
        Ok(())
    }

    #[test]
    fn rejects_traversal() {
        assert!(source_file(Path::new("/tmp"), "../outside.wgsl").is_err());
    }
}
