//! Immutable Git source transport for the portable CI planner.
use super::{Policy, Result, checked, command, git_read::Checkout, tracker::sha};
use serde_json::{Value, json};
use std::{fs, path::Path};

fn git(root: &Path, args: &[&str]) -> Result<String> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()?;
    checked("git", output)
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
    let checkout = Checkout::open(root)?;
    let mut files = checkout.blobs(head, |path| {
        if matches!(path, "rust-toolchain.toml" | "rust-toolchain") {
            return true;
        }
        path.strip_prefix(".github/workflows/").is_some_and(|name| {
            !name.contains('/')
                && matches!(
                    Path::new(name)
                        .extension()
                        .and_then(std::ffi::OsStr::to_str),
                    Some("yml" | "yaml")
                )
        })
    })?;
    if files.remove("rust-toolchain").is_some() {
        return Err("use a native rust-toolchain.toml rather than rust-toolchain".into());
    }
    let manifest = files.remove("rust-toolchain.toml");
    let workflows = files;
    Ok(
        json!({ "base":base, "head":head, "branch":branch, "workflows":workflows, "toolchain_manifest":manifest }),
    )
}

fn field<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value[key]
        .as_str()
        .ok_or_else(|| format!("Missing {key} in CI report").into())
}

pub fn run(policy: &Policy, args: &[String]) -> Result<()> {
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
