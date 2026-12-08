//! Read and update the two reviewed strict policy call sites together.
use super::{Policy, Result, checked, git_read::Checkout};
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

pub fn run(policy: &Policy, args: &[String]) -> Result<()> {
    let rust = policy.root.join(".github/workflows/rust-sccache.yml");
    let source = policy.root.join(".github/workflows/source-quality.yml");
    let revision = match args {
        [] => None,
        [mirror, revision] => {
            if !super::tracker::sha(revision) {
                return Err("Expected full immutable strict policy SHA".into());
            }
            let mirror = Path::new(mirror).canonicalize()?;
            checked(
                "Git lineage",
                Command::new("git")
                    .current_dir(&mirror)
                    .args(["merge-base", "--is-ancestor", revision, "origin/ci-policy"])
                    .output()?,
            )?;
            let wanted = [
                "scripts/strict_clippy.sh",
                ".github/actions/python-strict/action.yml",
                "policy-wasm/module.json",
            ];
            let checkout = Checkout::open(&mirror)?;
            let found = checkout.blobs(revision, |path| wanted.contains(&path))?;
            if !wanted.iter().all(|path| found.contains_key(*path)) {
                return Err("Strict policy source bundle is incomplete".into());
            }
            Some(revision)
        }
        _ => {
            return Err("usage: ci-host strict-policy-pin [RUST_SKILLS2_MIRROR MERGED_SHA]".into());
        }
    };
    let result:Value=policy.execute("strict-policy-pin",&json!({"rust":fs::read_to_string(&rust)?,"source":fs::read_to_string(&source)?,"revision":revision}))?;
    if revision.is_some() {
        fs::write(rust, super::github::string(&result, "rust")?)?;
        fs::write(source, super::github::string(&result, "source")?)?;
    }
    println!("{}", super::github::string(&result, "revision")?);
    Ok(())
}
