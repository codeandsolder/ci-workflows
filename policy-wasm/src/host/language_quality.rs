//! Discover and check the exact tracked source set without a language runtime.
use regex::Regex;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::Path,
    process::{Command, Stdio},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const LANGUAGES: [&str; 7] = [
    "java",
    "rust",
    "javascript",
    "typescript",
    "python",
    "wgsl",
    "shell",
];

fn extension_language(extension: &str) -> Option<&'static str> {
    match extension {
        "java" => return Some("java"),
        "rs" => return Some("rust"),
        _ => {}
    }
    match extension.to_ascii_lowercase().as_str() {
        "wgsl" => Some("wgsl"),
        "js" | "mjs" | "cjs" | "jsx" => Some("javascript"),
        "ts" | "mts" | "cts" | "tsx" => Some("typescript"),
        "py" | "pyi" | "pyw" => Some("python"),
        "sh" | "bash" | "zsh" => Some("shell"),
        _ => None,
    }
}

fn shell_script(path: &Path, pattern: &Regex) -> Result<bool> {
    let mut buffer = [0; 256];
    let len = File::open(path)?.read(&mut buffer)?;
    let line = buffer[..len]
        .split(|b| *b == b'\n')
        .next()
        .unwrap_or_default();
    Ok(pattern.is_match(&String::from_utf8_lossy(line)))
}

const WGSL_CONFIG: &str = ".github/wgsl-quality.json";

struct Discovery {
    sources: BTreeMap<&'static str, Vec<String>>,
    tracked_wgsl: Vec<String>,
    wgsl_config_tracked: bool,
    validate_wgsl: bool,
}

/// Compare the complete downstream tracked tree to an immutable upstream ancestor, not
/// merely the latest PR delta. Renames become deletion plus addition, so the
/// destination is checked even if its contents did not change.
fn downstream_paths(root: &Path, baseline: &str) -> Result<BTreeSet<String>> {
    if !matches!(baseline.len(), 40 | 64)
        || !baseline
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("Upstream source baseline must be a full lowercase Git commit ID".into());
    }
    let git = |args: &[&str]| {
        Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .stdin(Stdio::null())
            .output()
    };
    let commit = git(&["rev-parse", "--verify", &format!("{baseline}^{{commit}}")])?;
    if !commit.status.success() || String::from_utf8(commit.stdout)?.trim() != baseline {
        return Err("Upstream source baseline is not an available exact commit".into());
    }
    if !git(&["merge-base", "--is-ancestor", baseline, "HEAD"])?
        .status
        .success()
    {
        return Err("Upstream source baseline is not an ancestor of the caller HEAD".into());
    }
    let changed = git(&[
        "diff",
        "--name-only",
        "--no-renames",
        "--no-ext-diff",
        "--no-textconv",
        "--ignore-submodules=none",
        "-z",
        baseline,
        "--",
    ])?;
    if !changed.status.success() {
        return Err("Cannot compare tracked sources with upstream baseline".into());
    }
    Ok(String::from_utf8(changed.stdout)?
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect())
}

fn detect(root: &Path, baseline: Option<&str>) -> Result<Discovery> {
    let changed = baseline
        .map(|base| downstream_paths(root, base))
        .transpose()?;
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["ls-files", "--cached", "--full-name", "-z"])
        .output()?;
    if !output.status.success() {
        return Err("Cannot enumerate tracked sources".into());
    }
    let paths = String::from_utf8(output.stdout)?;
    let shell = Regex::new(r"^#![^\n]*(?:/|\s)(?:ba|da|k|z)?sh(?:\s|$)")?;
    let mut sources: BTreeMap<_, Vec<_>> = LANGUAGES
        .into_iter()
        .map(|name| (name, Vec::new()))
        .collect();
    let selected = |path: &str| changed.as_ref().is_none_or(|paths| paths.contains(path));
    let wgsl_config_tracked = paths.split('\0').any(|path| path == WGSL_CONFIG);
    let config_changed = changed
        .as_ref()
        .map_or(wgsl_config_tracked, |paths| paths.contains(WGSL_CONFIG));
    let mut tracked_wgsl = Vec::new();
    for path in paths.split('\0').filter(|path| !path.is_empty()) {
        let name = path.rsplit('/').next().ok_or("Missing source name")?;
        let extension = name.rsplit_once('.').map(|(_, ext)| ext);
        let language = extension.and_then(extension_language);
        if language.is_none() && extension.is_some_and(|ext| !ext.is_empty()) {
            continue;
        }
        // WGSL compositions may need unmodified upstream fragments. Keep their
        // complete tracked inventory separately; other inherited files need not
        // even be opened to detect an extensionless shell shebang.
        if !selected(path) && language != Some("wgsl") {
            continue;
        }
        let actual = root.join(path);
        if !actual.starts_with(root) {
            return Err("Git listed a path outside the caller checkout".into());
        }
        let metadata = match fs::symlink_metadata(&actual) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        if !metadata.is_file() {
            continue;
        }
        if !actual.canonicalize()?.starts_with(root) {
            return Err("Tracked source escapes checkout".into());
        }
        let language = if let Some(language) = language {
            Some(language)
        } else {
            shell_script(&actual, &shell)?.then_some("shell")
        };
        if language == Some("wgsl") {
            tracked_wgsl.push(path.to_owned());
        }
        if let Some(language) = language
            && (selected(path) || (language == "wgsl" && config_changed))
        {
            sources
                .get_mut(language)
                .ok_or("Unknown language")?
                .push(path.to_owned());
        }
    }
    // Deletions can invalidate composition references even when no selected
    // WGSL file remains. A changed composition also requires a full recheck.
    let validate_wgsl = config_changed
        || !sources["wgsl"].is_empty()
        || changed.as_ref().is_some_and(|paths| {
            paths.iter().any(|path| {
                Path::new(path)
                    .extension()
                    .and_then(std::ffi::OsStr::to_str)
                    .and_then(extension_language)
                    == Some("wgsl")
            })
        });
    Ok(Discovery {
        sources,
        tracked_wgsl,
        wgsl_config_tracked,
        validate_wgsl,
    })
}

fn report(discovery: &Discovery) -> Value {
    let sources = &discovery.sources;
    let mut report = json!({"format": 1, "wgsl_tracked": discovery.tracked_wgsl, "wgsl_config_tracked": discovery.wgsl_config_tracked});
    for (name, paths) in sources {
        report[*name] = json!(paths);
        report[format!("has_{name}")] = json!(!paths.is_empty());
    }
    report["has_javascript"] =
        json!(!sources["javascript"].is_empty() || !sources["typescript"].is_empty());
    report["has_wgsl"] = json!(discovery.validate_wgsl);
    report
}

pub fn detect_cli(root: &Path, args: &[String]) -> Result<()> {
    let (baseline, args) = match args {
        [flag, baseline, rest @ ..] if flag == "--upstream-baseline" => {
            (Some(baseline.as_str()), rest)
        }
        [flag] if flag == "--upstream-baseline" => {
            return Err("Missing upstream source baseline commit".into());
        }
        _ => (None, args),
    };
    let (manifest, output) = match args {
        [manifest] => (manifest, None),
        [manifest, output] => (manifest, Some(output)),
        _ => return Err("Expected [--upstream-baseline COMMIT] MANIFEST [GITHUB_OUTPUT]".into()),
    };
    let discovery = detect(root, baseline)?;
    let report = report(&discovery);
    let mut file = File::create(manifest)?;
    serde_json::to_writer(&mut file, &report)?;
    writeln!(file)?;
    let sources = &discovery.sources;
    if let Some(output) = output {
        let mut file = OpenOptions::new().create(true).append(true).open(output)?;
        for (name, paths) in sources {
            writeln!(file, "has_{name}={}", report[format!("has_{name}")])?;
            writeln!(file, "{name}_count={}", paths.len())?;
        }
    }
    let counts = LANGUAGES
        .map(|name| format!("{name} {}", sources[name].len()))
        .join(", ");
    if let Some(baseline) = baseline {
        println!("Downstream sources relative to {baseline}: {counts}");
    } else {
        println!("Tracked sources: {counts}");
    }
    Ok(())
}

fn verified_paths(root: &Path, report: &Value, language: &str) -> Result<Vec<String>> {
    report[language]
        .as_array()
        .ok_or("Missing source array in manifest")?
        .iter()
        .map(|value| {
            let path = value.as_str().ok_or("Unsafe tracked source path")?;
            if path.is_empty()
                || path.starts_with('/')
                || path.split('/').any(|p| matches!(p, "." | ".." | ""))
            {
                return Err(format!("Unsafe tracked source path: {path}").into());
            }
            let actual = root.join(path).canonicalize()?;
            if !actual.starts_with(root) || !actual.is_file() {
                return Err(format!("Tracked source escapes checkout: {path}").into());
            }
            Ok(path.to_owned())
        })
        .collect()
}

fn run_batch(root: &Path, tool: &str, args: &[String], silent: bool) -> Result<u8> {
    let mut cmd = Command::new(tool);
    cmd.current_dir(root).args(args);
    if silent {
        cmd.stdin(Stdio::null()).stdout(Stdio::null());
    }
    Ok(u8::try_from(cmd.status()?.code().unwrap_or(1))?)
}

fn quality(root: &Path, mode: &str, manifest: &Value, tool: &str, format: bool) -> Result<u8> {
    if manifest["format"] != 1 {
        return Err("Unexpected source manifest format".into());
    }
    match mode {
        "shellcheck" => {
            let mut paths = verified_paths(root, manifest, "shell")?;
            let original = paths.len();
            paths.retain(|path| {
                !Path::new(path)
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("zsh"))
            });
            let skipped = original - paths.len();
            let status = if paths.is_empty() {
                0
            } else {
                let args: Vec<_> = ["--severity=warning".into(), "--".into()]
                    .into_iter()
                    .chain(paths)
                    .collect();
                run_batch(root, tool, &args, false)?
            };
            if skipped > 0 {
                println!("ShellCheck cannot analyze {skipped} Zsh file(s); shfmt parses those.");
            }
            Ok(status)
        }
        "shfmt" | "javascript" => {
            let paths = if mode == "shfmt" {
                verified_paths(root, manifest, "shell")?
            } else {
                let mut paths = verified_paths(root, manifest, "javascript")?;
                paths.extend(verified_paths(root, manifest, "typescript")?);
                paths
            };
            let mut status = 0;
            for batch in paths.chunks(80) {
                let args: Vec<String> = if mode == "shfmt" {
                    format
                        .then_some("--diff".into())
                        .into_iter()
                        .chain(batch.iter().map(|path| format!("./{path}")))
                        .collect()
                } else {
                    ["-D".into(), "correctness".into(), "--".into()]
                        .into_iter()
                        .chain(batch.iter().cloned())
                        .collect()
                };
                let result = run_batch(root, tool, &args, mode == "shfmt" && !format)?;
                if result != 0 {
                    status = result;
                }
            }
            Ok(status)
        }
        _ => Err("Unknown source module".into()),
    }
}

pub fn run_cli(root: &Path, args: &[String]) -> Result<u8> {
    let (mode, manifest, tool, format) = match args {
        [mode, manifest, tool] => (mode, manifest, tool, false),
        [mode, manifest, tool, flag] if flag == "--format" => (mode, manifest, tool, true),
        _ => return Err("Expected MODULE MANIFEST EXECUTABLE [--format]".into()),
    };
    quality(
        root,
        mode,
        &serde_json::from_slice(&fs::read(manifest)?)?,
        tool,
        format,
    )
}

#[cfg(test)]
#[path = "../../tests/native/language_quality.rs"]
mod tests;
