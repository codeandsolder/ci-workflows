//! Immutable Git-tree comparison for both hosted and local validation.
use super::tracker::sha as full_sha;
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const COMMON_PATHS: &[&str] = &[
    ".github/provider-validation-scopes.json",
    ".github/workflows/provider-ci.yml",
    ".github/workflows/merge-gate.yml",
    "policy-wasm/src/host/git_validation.rs",
    "policy-wasm/src/host/main.rs",
    "policy-wasm/host.sh",
    "policy-wasm/install-host.sh",
    "policy-wasm/wasmer.sh",
    "policy-wasm/src/merge_gate.rs",
    "policy-wasm/tests/native/git_validation.rs",
    "policy-wasm/run.sh",
];

fn git(root: &Path, args: &[&str]) -> std::io::Result<Output> {
    Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .stdin(Stdio::null())
        .output()
}

fn git_text(root: &Path, args: &[&str]) -> Option<String> {
    let output = git(root, args).ok()?;
    output.status.success().then_some(())?;
    String::from_utf8(output.stdout).ok()
}

fn commit_id(sha: &str) -> bool {
    full_sha(sha) && sha.bytes().any(|b| b != b'0')
}

fn has_commit(root: &Path, sha: &str) -> bool {
    commit_id(sha)
        && git_text(root, &["cat-file", "-t", sha]).is_some_and(|kind| kind.trim() == "commit")
}

fn event_baseline(root: &Path, event: &str, payload: &Value, head: &str) -> Option<String> {
    match event {
        "pull_request" => {
            if !has_commit(root, head) {
                return None;
            }
            // cat-file preserves the actual merge parent even in shallow checkouts.
            let commit = git_text(root, &["cat-file", "-p", head])?;
            let parents: Vec<_> = commit
                .split("\n\n")
                .next()?
                .lines()
                .filter_map(|line| line.strip_prefix("parent ").filter(|sha| full_sha(sha)))
                .collect();
            (parents.len() == 2).then(|| parents[0].to_owned())
        }
        "push" => {
            if payload["ref"]
                .as_str()
                .is_some_and(|r| !r.starts_with("refs/heads/"))
            {
                return None;
            }
            payload["before"].as_str().map(str::to_owned)
        }
        "merge_group" => payload["merge_group"]["base_sha"]
            .as_str()
            .map(str::to_owned),
        _ => None,
    }
}

struct Comparison<'a> {
    root: &'a Path,
    base: &'a str,
    head: &'a str,
    valid: bool,
}

impl<'a> Comparison<'a> {
    fn new(root: &'a Path, base: &'a str, head: &'a str) -> Self {
        Self {
            root,
            base,
            head,
            valid: has_commit(root, base) && has_commit(root, head),
        }
    }

    fn changed(&self, specs: &[String]) -> Option<bool> {
        if !self.valid {
            return None;
        }
        let output = Command::new("git")
            .arg("-C")
            .arg(self.root)
            .args([
                "diff",
                "--quiet",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                "--ignore-submodules=none",
                self.base,
                self.head,
                "--",
            ])
            .args(specs)
            .stdin(Stdio::null())
            .output()
            .ok()?;
        match output.status.code()? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }
}

fn glob_specs<'a>(paths: impl IntoIterator<Item = &'a str>) -> Result<Vec<String>> {
    let paths: BTreeSet<_> = paths.into_iter().collect();
    if paths.is_empty()
        || paths.iter().any(|path| {
            path.is_empty()
                || path.starts_with(['!', ':', '/'])
                || path.contains(['?', '+', '[', ']', '\\'])
        })
    {
        return Err("Expected non-empty positive Git-compatible path globs".into());
    }
    Ok(paths
        .into_iter()
        .map(|p| format!(":(top,glob){p}"))
        .collect())
}

fn select_all(
    root: &Path,
    event: &str,
    payload: &Value,
    scopes: &BTreeMap<String, Vec<String>>,
) -> Result<BTreeMap<String, bool>> {
    let head = git_text(root, &["rev-parse", "HEAD"]).unwrap_or_default();
    let head = head.trim();
    let base = event_baseline(root, event, payload, head).unwrap_or_default();
    let compare = Comparison::new(root, &base, head);
    let common = compare.changed(&glob_specs(COMMON_PATHS.iter().copied())?) != Some(false);
    scopes
        .iter()
        .map(|(name, paths)| {
            if !valid_name(name) {
                return Err("Invalid validation scope name".into());
            }
            let specs = glob_specs(paths.iter().map(String::as_str))?;
            Ok((
                name.clone(),
                common || compare.changed(&specs) != Some(false),
            ))
        })
        .collect()
}

fn valid_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes.next().is_some_and(|b| b.is_ascii_alphanumeric())
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

pub fn provider_scope(root: &Path) -> Result<()> {
    let scopes = serde_json::from_slice(&fs::read(
        root.join(".github/provider-validation-scopes.json"),
    )?)?;
    let payload: Value = serde_json::from_slice(&fs::read(std::env::var("GITHUB_EVENT_PATH")?)?)?;
    let event = std::env::var("GITHUB_EVENT_NAME")?;
    let mut out = OpenOptions::new()
        .create(true)
        .append(true)
        .open(std::env::var("GITHUB_OUTPUT")?)?;
    for (name, selected) in select_all(root, &event, &payload, &scopes)? {
        println!("{name}: selected={selected}");
        writeln!(out, "{name}={selected}")?;
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Operation {
    name: String,
    paths: Vec<String>,
    command: String,
}

fn operations(source: &str) -> Result<Vec<Operation>> {
    let operations: Vec<Operation> = serde_json::from_str(source)?;
    let mut names = BTreeSet::new();
    if operations.is_empty() {
        return Err("Expected a nonempty array of path-scoped commands".into());
    }
    for op in &operations {
        if !valid_name(&op.name) || !names.insert(&op.name) {
            return Err("Expected a unique operation name".into());
        }
        if op.command.trim().is_empty() {
            return Err(format!("Missing command for {}", op.name).into());
        }
        if op.paths.is_empty()
            || op.paths.iter().any(|path| {
                path.chars().any(|c| c.is_ascii_control())
                    || path.split('/').any(|part| matches!(part, "" | "." | ".."))
            })
        {
            return Err(format!(
                "Expected literal repository-relative files or directories for {}",
                op.name
            )
            .into());
        }
    }
    Ok(operations)
}

fn run_operations(root: &Path, base: &str, head: &str, operations: Vec<Operation>) -> Result<u8> {
    let comparison = Comparison::new(root, base, head);
    for op in operations {
        let specs: BTreeSet<_> = op
            .paths
            .iter()
            .map(String::as_str)
            .chain(std::iter::once(".github/workflows"))
            .map(|path| format!(":(top,literal){path}"))
            .collect();
        let specs: Vec<_> = specs.into_iter().collect();
        let prefix = format!("Path-scoped validation [{}]:", op.name);
        match comparison.changed(&specs) {
            Some(false) => {
                println!("{prefix} unchanged contract ({base} -> {head})");
                continue;
            }
            Some(true) => println!("{prefix} changed contract ({base} -> {head})"),
            None => println!("{prefix} explicit qualification or unavailable comparison"),
        }
        let status = Command::new("bash")
            .args(["-euo", "pipefail", "-c", &op.command])
            .current_dir(root)
            .status()?;
        if !status.success() {
            return Ok(u8::try_from(
                status.code().ok_or("Validation interrupted")?,
            )?);
        }
    }
    Ok(0)
}

pub fn changed_validation(root: &Path, args: &[String]) -> Result<u8> {
    let (github, base_or_event, event_file, head, source) = match args {
        [mode, base, head, source] if mode == "commits" => (false, base, None, head, source),
        [mode, event, event_file, head, source] if mode == "github" =>
            (true, event, Some(event_file), head, source),
        _ => return Err("Expected github EVENT EVENT_FILE HEAD OPERATIONS_JSON or commits BASE HEAD OPERATIONS_JSON".into()),
    };
    let ops = operations(source)?;
    let actual = git_text(root, &["rev-parse", "HEAD"]).ok_or("Repository HEAD unavailable")?;
    if !has_commit(root, head) || actual.trim() != head {
        return Err("Candidate must be the exact checked-out commit".into());
    }
    let base = if let Some(file) = event_file {
        let payload = serde_json::from_slice(&fs::read(file)?)?;
        event_baseline(root, base_or_event, &payload, head).unwrap_or_default()
    } else {
        base_or_event.clone()
    };
    if github
        && commit_id(&base)
        && !has_commit(root, &base)
        && !git(
            root,
            &[
                "fetch",
                "--no-recurse-submodules",
                "--no-tags",
                "origin",
                &base,
            ],
        )
        .is_ok_and(|output| output.status.success())
    {
        eprintln!("Path-scoped validation: baseline fetch unavailable; qualifying fully");
    }
    if !github && !has_commit(root, &base) {
        return Err("Local baseline must be an immutable commit".into());
    }
    run_operations(root, &base, head, ops)
}

#[cfg(test)]
#[path = "../../tests/native/git_validation.rs"]
mod tests;
