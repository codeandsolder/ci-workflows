//! Immutable Git source transport for the portable CI planner.
use super::{Policy, Result, checked, command, tracker::sha};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::Path};

fn git(root: &Path, args: &[&str]) -> Result<String> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()?;
    checked("git", output)
}

struct Entry<'a> {
    mode: &'a str,
    kind: &'a str,
    object: &'a str,
    name: &'a str,
}

fn entries(tree: &str) -> Result<Vec<Entry<'_>>> {
    tree.split_terminator('\0')
        .map(|entry| {
            let (header, name) = entry.split_once('\t').ok_or("Malformed Git tree entry")?;
            let mut fields = header.split(' ');
            let mode = fields.next().ok_or("Missing Git mode")?;
            let kind = fields.next().ok_or("Missing Git type")?;
            let object = fields.next().ok_or("Missing Git object")?;
            if fields.next().is_some() || !sha(object) || name.is_empty() {
                return Err("Malformed Git tree entry".into());
            }
            Ok(Entry {
                mode,
                kind,
                object,
                name,
            })
        })
        .collect()
}

fn blob(root: &Path, entry: &Entry<'_>) -> Result<String> {
    if !matches!(entry.mode, "100644" | "100755") || entry.kind != "blob" {
        return Err(format!("CI input must be a tracked regular file: {}", entry.name).into());
    }
    git(root, &["cat-file", "blob", entry.object])
}

fn immutable_commit(root: &Path, commit: &str) -> Result<()> {
    if !sha(commit)
        || git(
            root,
            &["rev-parse", "--verify", &format!("{commit}^{{commit}}")],
        )?
        .trim()
            != commit
    {
        return Err("CI planning requires immutable base and head commit SHAs".into());
    }
    Ok(())
}

fn request(root: &Path, base: &str, head: &str, branch: &str) -> Result<Value> {
    immutable_commit(root, base)?;
    immutable_commit(root, head)?;
    git(root, &["check-ref-format", &format!("refs/heads/{branch}")])?;
    git(root, &["merge-base", "--is-ancestor", base, head])?;
    let tree = git(
        root,
        &["ls-tree", "-r", "-z", head, "--", ".github/workflows"],
    )?;
    let mut workflows = BTreeMap::new();
    for entry in entries(&tree)? {
        let Some(name) = entry.name.strip_prefix(".github/workflows/") else {
            continue;
        };
        if !name.contains('/')
            && matches!(
                Path::new(name)
                    .extension()
                    .and_then(std::ffi::OsStr::to_str),
                Some("yml" | "yaml")
            )
        {
            workflows.insert(entry.name, blob(root, &entry)?);
        }
    }
    if !git(root, &["ls-tree", "-r", "-z", head, "--", "rust-toolchain"])?.is_empty() {
        return Err("use a native rust-toolchain.toml rather than rust-toolchain".into());
    }
    let tree = git(
        root,
        &["ls-tree", "-r", "-z", head, "--", "rust-toolchain.toml"],
    )?;
    let toolchain = entries(&tree)?;
    let manifest = match toolchain.as_slice() {
        [] => None,
        [entry] if entry.name == "rust-toolchain.toml" => Some(blob(root, entry)?),
        _ => return Err("rust-toolchain.toml must be a tracked regular file".into()),
    };
    Ok(
        json!({ "base":base, "head":head, "branch":branch, "workflows":workflows, "toolchain_manifest":manifest }),
    )
}

fn field<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value[key]
        .as_str()
        .ok_or_else(|| format!("Missing {key} in CI report").into())
}

pub(super) fn run(policy: &Policy, args: &[String]) -> Result<()> {
    let (operation, input) = match args {
        [mode, base, head, branch] if mode == "plan" =>
            ("ci-plan", request(&policy.root, base, head, branch)?),
        [mode, workflow, inputs] if mode == "contract" => (
            "ci-contract", json!({"workflow":fs::read_to_string(workflow)?, "inputs":serde_json::from_str::<Value>(inputs)?})
        ),
        [mode, report] if mode == "verify" => {
            let mut report: Value = serde_json::from_slice(&fs::read(report)?)?;
            let head = field(&report, "head")?;
            if checked("git", command("git", ["rev-parse", "HEAD"], None)?)?.trim() != head {
                return Err("validation evidence is for a different HEAD".into());
            }
            let source = request(&policy.root, field(&report, "base")?, head, field(&report["plan"], "branch")?)?;
            report["request"] = source;
            ("ci-verify", report)
        }
        _ => return Err("usage: ci-host ci-plan plan BASE HEAD BRANCH | contract WORKFLOW INPUTS_JSON | verify REPORT".into()),
    };
    let result: Value = policy.execute(operation, &input)?;
    println!("{}", serde_json::to_string(&result)?);
    Ok(())
}
