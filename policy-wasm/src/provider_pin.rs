//! Immutable provider self-pin policy, including the reviewed security overlay.
use crate::{
    workflow::full_sha,
    yaml::{field, get, parse_with_merges},
};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    io,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const SECURITY: &str = "8de5c29b43d0dca1c58ee0753911a234bf6717ca";
const STRICT: &str = ".github/workflows/rust-sccache.yml";
const OLD_QUARANTINE: &str = "uses: ./.ci-workflows/.github/actions/cargo-release-quarantine";

#[derive(Deserialize)]
struct Request {
    workflow: String,
    main: BTreeMap<String, u64>,
    approved: BTreeSet<String>,
    now: u64,
    overlay: Option<Overlay>,
}

#[derive(Deserialize)]
struct Overlay {
    revision: String,
    lineage: BTreeSet<String>,
    parents: Vec<String>,
    paths: Vec<String>,
    before: String,
    after: String,
}

#[derive(Debug, Serialize)]
struct Decision {
    revision: String,
    overlay: Option<String>,
    verified: bool,
}

fn verify_overlay(
    evidence: &Overlay,
    revision: &str,
    overlay: &str,
    main: &BTreeMap<String, u64>,
) -> Result<()> {
    let replacement = format!(
        "uses: codeandsolder/ci-workflows/.github/actions/cargo-release-quarantine@{SECURITY}"
    );
    if evidence.revision != overlay
        || !evidence.lineage.contains(overlay)
        || evidence.parents != [revision]
        || evidence.paths != [STRICT]
        || evidence.before.matches(OLD_QUARANTINE).count() != 1
        || evidence.after != evidence.before.replacen(OLD_QUARANTINE, &replacement, 1)
        || !main.contains_key(SECURITY)
    {
        return Err(
            "Security bootstrap must change only the pinned quarantine action on the aged provider"
                .into(),
        );
    }
    Ok(())
}

fn verify(request: &Request) -> Result<Decision> {
    let pattern = Regex::new(
        r"(?m)^[ \t]+uses:[ \t]+(codeandsolder/ci-workflows/(\.github/workflows/[^/\s@#]+)@([^\s#]+))([ \t]*#[^\n]*)?[ \t]*$",
    )?;
    // Check actual parsed job calls as well as the literal marker lines.
    // An unmarked quoted/aliased call or a newly named workflow cannot be
    // hidden by a commented-out reference matching the marker regex.
    let doc = parse_with_merges(&request.workflow)?;
    let jobs = get(&doc, "jobs")
        .and_then(crate::yaml::Node::as_mapping)
        .ok_or("Missing workflow jobs")?;
    let mut calls = BTreeMap::<&str, usize>::new();
    for job in jobs.values() {
        if let Some(uses) = field(job, "uses")
            && uses
                .get(.."codeandsolder/ci-workflows/".len())
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("codeandsolder/ci-workflows/"))
        {
            *calls.entry(uses).or_default() += 1;
        }
    }
    let mut ordinary = BTreeSet::new();
    let mut security = None;
    for pin in pattern.captures_iter(&request.workflow) {
        let uses = pin.get(1).ok_or("Missing provider call")?.as_str();
        let workflow = pin.get(2).ok_or("Missing workflow path")?.as_str();
        let revision = pin.get(3).ok_or("Missing revision")?.as_str();
        let count = calls
            .get_mut(uses)
            .ok_or("Unexpected provider pin marker")?;
        *count = count
            .checked_sub(1)
            .ok_or("Duplicate provider pin marker")?;
        if !full_sha(revision) {
            return Err("Provider must be pinned to an immutable SHA".into());
        }
        match pin.get(4).map_or("", |marker| marker.as_str().trim()) {
            "# ci-for-ci" => { ordinary.insert(revision); }
            "# ci-for-ci-security" if workflow == STRICT && security.is_none() => security = Some(revision),
            _ => return Err("Provider self-pins must track ci-for-ci; only the strict workflow may use the security overlay".into()),
        }
    }
    if calls.values().any(|&count| count != 0) {
        return Err("All shared provider workflow calls need literal approved pin markers".into());
    }
    let mut ordinary = ordinary.into_iter();
    let revision = ordinary
        .next()
        .ok_or("No pinned ordinary shared provider workflows")?;
    if ordinary.next().is_some() {
        return Err("Shared provider workflows must use one revision".into());
    }
    if !request.approved.contains(revision) {
        return Err("Provider revision is outside ci-for-ci first-parent history".into());
    }
    let time = request
        .main
        .get(revision)
        .ok_or("Provider revision is not on first-parent main history")?;
    if request
        .now
        .checked_sub(*time)
        .is_none_or(|age| age < 7 * 86400)
    {
        return Err("Provider revision has not completed its seven-day quarantine".into());
    }
    let verified = match (security, &request.overlay) {
        (None, None) => true,
        (Some(overlay), Some(evidence)) => {
            verify_overlay(evidence, revision, overlay, &request.main)?;
            true
        }
        (Some(_), None) => false,
        (None, Some(_)) => return Err("Unexpected overlay evidence".into()),
    };
    Ok(Decision {
        revision: revision.to_owned(),
        overlay: security.map(str::to_owned),
        verified,
    })
}

pub fn execute() -> Result<()> {
    let request = serde_json::from_reader(io::stdin().lock())?;
    serde_json::to_writer(io::stdout().lock(), &verify(&request)?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn request() -> Value {
        let old = "a".repeat(40);
        let young = "b".repeat(40);
        let older = "c".repeat(40);
        let now = 2_000_000;
        json!({
            "workflow": format!("jobs:\n  rust:\n    uses: codeandsolder/ci-workflows/.github/workflows/rust-sccache.yml@{old} # ci-for-ci\n  gate:\n    uses: codeandsolder/ci-workflows/.github/workflows/merge-gate.yml@{old} # ci-for-ci\n"),
            "main": {(&old): now-7*86400, (&young): now-7*86400+1, (&older): now-7*86400-1, (SECURITY): now},
            "approved": [old, young, older],
            "now": now,
            "overlay": null
        })
    }

    fn decide(value: &Value) -> Result<Decision> {
        verify(&serde_json::from_value(value.clone())?)
    }

    #[test]
    fn exact_age_approval_and_single_immutable_revision() -> Result<()> {
        let mut input = request();
        assert!(decide(&input)?.verified);
        let old = "a".repeat(40);
        let source = input["workflow"]
            .as_str()
            .ok_or("missing fixture")?
            .to_owned();
        for revision in ["b".repeat(40), "d".repeat(40), "main".to_owned()] {
            input["workflow"] = json!(source.replace(&old, &revision));
            assert!(decide(&input).is_err());
        }
        input["workflow"] = json!(source.replacen(&old, &"c".repeat(40), 1));
        assert!(decide(&input).is_err());
        input["workflow"] = json!(format!(
            "{source}  extra:\n    uses: \"codeandsolder/ci-workflows/.github/workflows/new_workflow.yaml@main\"\n"
        ));
        assert!(decide(&input).is_err());
        input["workflow"] = json!(format!(
            "{source}  extra:\n    uses: CODEANDSOLDER/CI-WORKFLOWS/.github/workflows/new_workflow.yaml@main\n"
        ));
        assert!(decide(&input).is_err());
        input["workflow"] = json!(source.replace("# ci-for-ci", "# main"));
        assert!(decide(&input).is_err());
        input["workflow"] = json!("");
        assert!(decide(&input).is_err());
        input["workflow"] = json!(source);
        input["approved"] = json!([]);
        assert!(decide(&input).is_err());
        input["approved"] = json!([old]);
        input["main"] = json!({});
        assert!(decide(&input).is_err());
        Ok(())
    }

    #[test]
    fn security_overlay_requires_exact_reviewed_lineage_and_only_the_action_change() -> Result<()> {
        let mut input = request();
        let base = "a".repeat(40);
        let overlay = "d".repeat(40);
        let source = input["workflow"]
            .as_str()
            .ok_or("missing fixture")?
            .replacen(
                &format!("{base} # ci-for-ci"),
                &format!("{overlay} # ci-for-ci-security"),
                1,
            );
        input["workflow"] = json!(source);
        let decision = decide(&input)?;
        assert!(!decision.verified);
        assert_eq!(decision.overlay.as_deref(), Some(overlay.as_str()));
        let evidence = json!({
            "revision": overlay,
            "lineage": [overlay],
            "parents": [base],
            "paths": [STRICT],
            "before": OLD_QUARANTINE,
            "after": format!("uses: codeandsolder/ci-workflows/.github/actions/cargo-release-quarantine@{SECURITY}")
        });
        input["overlay"] = evidence.clone();
        assert!(decide(&input)?.verified);
        for (field, invalid) in [
            ("revision", json!("c".repeat(40))),
            ("lineage", json!([])),
            ("parents", json!(["b".repeat(40)])),
            ("paths", json!([STRICT, "Cargo.lock"])),
            (
                "after",
                json!(format!("{}\ncontinue-on-error: true", evidence["after"])),
            ),
            (
                "before",
                json!(format!("{OLD_QUARANTINE}\n{OLD_QUARANTINE}")),
            ),
        ] {
            input["overlay"] = evidence.clone();
            input["overlay"][field] = invalid;
            assert!(decide(&input).is_err(), "{field}");
        }
        input["overlay"] = evidence;
        input["main"]
            .as_object_mut()
            .ok_or("missing history")?
            .remove(SECURITY);
        assert!(decide(&input).is_err());
        Ok(())
    }
}
