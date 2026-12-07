//! Enforce immutable, manually approved provider self-pins and the seven-day age.
use crate::workflow::full_sha;
use regex::Regex;
use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fs,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

fn verify(
    source: &str,
    main: &BTreeMap<String, u64>,
    approved: &BTreeSet<String>,
    now: u64,
) -> Result<String, Box<dyn Error>> {
    let pattern = Regex::new(
        r"(?m)\buses:\s*codeandsolder/ci-workflows/\.github/workflows/[a-z0-9-]+\.yml@([^\s#]+)([^\n]*)",
    )?;
    let mut revisions = BTreeSet::new();
    for pin in pattern.captures_iter(source) {
        if pin[2].trim() != "# ci-for-ci" {
            return Err("Provider self-pins must track ci-for-ci".into());
        }
        let revision = pin[1].to_owned();
        if !full_sha(&revision) {
            return Err("Provider must be pinned to an immutable SHA".into());
        }
        revisions.insert(revision);
    }
    if revisions.len() != 1 {
        return Err("Shared provider workflows must use one revision".into());
    }
    let revision = revisions.into_iter().next().ok_or("Missing provider pin")?;
    if !approved.contains(&revision) {
        return Err("Provider revision is outside ci-for-ci first-parent history".into());
    }
    let time = main
        .get(&revision)
        .ok_or("Provider revision is not on first-parent main history")?;
    if now.checked_sub(*time).is_none_or(|age| age < 7 * 86400) {
        return Err("Provider revision has not completed its seven-day quarantine".into());
    }
    Ok(revision)
}

fn history(root: &Path, reference: &str) -> Result<BTreeMap<String, u64>, Box<dyn Error>> {
    let result = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["log", "--first-parent", "--format=%H %ct", reference])
        .output()?;
    if !result.status.success() {
        return Err(format!("Cannot read immutable history of {reference}").into());
    }
    String::from_utf8(result.stdout)?
        .lines()
        .map(|line| {
            let (sha, time) = line.split_once(' ').ok_or("Invalid Git history record")?;
            Ok((sha.to_owned(), time.parse()?))
        })
        .collect()
}

pub fn execute(root: &Path) -> Result<(), Box<dyn Error>> {
    let main = history(root, "refs/remotes/origin/main")?;
    let approved = history(root, "refs/remotes/origin/ci-for-ci")?
        .into_keys()
        .collect();
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    println!(
        "{}",
        verify(
            &fs::read_to_string(root.join(".github/workflows/provider-ci.yml"))?,
            &main,
            &approved,
            now
        )?
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_single_aged_approved_immutable_revision_is_accepted() -> Result<(), Box<dyn Error>> {
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        let c = "c".repeat(40);
        let now = 2_000_000;
        let cutoff = now - 7 * 86400;
        let history = BTreeMap::from([
            (a.clone(), cutoff + 1),
            (b.clone(), cutoff),
            (c.clone(), cutoff - 1),
        ]);
        let approved = BTreeSet::from([a.clone(), b.clone(), c.clone()]);
        let workflow = |rust: &str, gate: &str| {
            format!(
                "uses: codeandsolder/ci-workflows/.github/workflows/rust-sccache.yml@{rust} # ci-for-ci\nuses: codeandsolder/ci-workflows/.github/workflows/merge-gate.yml@{gate} # ci-for-ci"
            )
        };
        assert_eq!(verify(&workflow(&b, &b), &history, &approved, now)?, b);
        assert!(verify(&workflow(&a, &a), &history, &approved, now).is_err());
        assert!(verify(&workflow("main", "main"), &history, &approved, now).is_err());
        assert!(verify(&workflow(&b, &c), &history, &approved, now).is_err());
        assert!(verify("", &history, &approved, now).is_err());
        assert_eq!(
            verify(
                &workflow(&c, &c),
                &history,
                &BTreeSet::from([b.clone(), c.clone()]),
                now
            )?,
            c
        );
        assert!(verify(&workflow(&b, &b), &history, &BTreeSet::from([c]), now).is_err());
        assert!(
            verify(
                &workflow(&b, &b).replace("# ci-for-ci", "# main"),
                &history,
                &approved,
                now
            )
            .is_err()
        );
        assert!(verify(&workflow(&b, &b), &BTreeMap::new(), &approved, now).is_err());
        Ok(())
    }
}
