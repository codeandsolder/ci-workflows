//! Read exact Git history and overlay evidence; WASI owns the pin decision.
use super::{Policy, Result, checked};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Deserialize)]
struct Decision {
    revision: String,
    overlay: Option<String>,
    verified: bool,
}

fn git(root: &Path, args: &[&str]) -> Result<String> {
    checked(
        "git",
        Command::new("git").current_dir(root).args(args).output()?,
    )
}

fn history(root: &Path, reference: &str) -> Result<BTreeMap<String, u64>> {
    git(
        root,
        &["log", "--first-parent", "--format=%H %ct", reference],
    )?
    .lines()
    .map(|line| {
        let (sha, time) = line.split_once(' ').ok_or("Invalid Git history record")?;
        Ok((sha.to_owned(), time.parse()?))
    })
    .collect()
}

fn overlay_evidence(root: &Path, base: &str, overlay: &str) -> Result<Value> {
    const WORKFLOW: &str = ".github/workflows/rust-sccache.yml";
    let lineage = history(root, "refs/remotes/origin/ci-for-ci-security")?;
    let parents = git(root, &["show", "-s", "--format=%P", overlay])?;
    let paths = git(
        root,
        &["diff", "--no-renames", "--name-only", "-z", base, overlay],
    )?;
    Ok(json!({
        "revision": overlay,
        "lineage": lineage.keys().collect::<Vec<_>>(),
        "parents": parents.split_whitespace().collect::<Vec<_>>(),
        "paths": paths.split_terminator('\0').collect::<Vec<_>>(),
        "before": git(root, &["show", &format!("{base}:{WORKFLOW}")])?,
        "after": git(root, &["show", &format!("{overlay}:{WORKFLOW}")])?
    }))
}

pub fn run(policy: &Policy) -> Result<()> {
    let root = &policy.root;
    let main = history(root, "refs/remotes/origin/main")?;
    let approved = history(root, "refs/remotes/origin/ci-for-ci")?;
    let mut request = json!({
        "workflow": fs::read_to_string(root.join(".github/workflows/provider-ci.yml"))?,
        "main": main,
        "approved": approved.keys().collect::<Vec<_>>(),
        "now": SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
        "overlay": null
    });
    let mut decision: Decision = policy.execute("provider-pin", &request)?;
    if !decision.verified {
        let overlay = decision
            .overlay
            .as_deref()
            .ok_or("Missing required overlay revision")?;
        request["overlay"] = overlay_evidence(root, &decision.revision, overlay)?;
        decision = policy.execute("provider-pin", &request)?;
    }
    if !decision.verified {
        return Err("Provider pin verification incomplete".into());
    }
    println!("{}", decision.revision);
    Ok(())
}
