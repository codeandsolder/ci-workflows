//! Classify an exact upstream tracking attempt without host capabilities.
use serde::Serialize;
use std::{collections::BTreeMap, error::Error, io};

#[derive(Debug, PartialEq, Eq, Serialize)]
struct Outcome {
    state: &'static str,
    reason: String,
}

fn result(state: &'static str, reason: impl Into<String>) -> Outcome {
    Outcome {
        state,
        reason: reason.into(),
    }
}

fn sha(value: &str) -> bool {
    value.len() == 40
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn assess(run: &BTreeMap<String, String>) -> Outcome {
    let get = |key: &str| run.get(key).map_or("", String::as_str);
    let fail = |reason: &str| result("failed", reason);
    let failed = [
        "OBSERVE", "PREPARE", "GENERATE", "VALIDATE", "PUBLISH", "RELEASE",
    ]
    .into_iter()
    .filter_map(|stage| {
        let status = get(stage);
        matches!(status, "failure" | "cancelled")
            .then(|| format!("{}: {status}", stage.to_ascii_lowercase()))
    })
    .collect::<Vec<_>>();
    if !failed.is_empty() {
        return result("failed", failed.join("; "));
    }
    if get("OBSERVE") != "success" {
        return fail("Observation did not succeed");
    }
    let ready = match get("STATUS") {
        "quarantined" => return result("pending", "Upstream snapshot quarantine"),
        "already-run" => return result("idle", ""),
        "ready" => true,
        "current" => false,
        _ => return fail("Unknown observation status"),
    };
    let mut expected = get("BASE");
    if ready {
        if get("PREPARE") != "success"
            || get("PREPARE_CHANGED") != "true"
            || !sha(get("PREPARED_HEAD"))
        {
            return fail("Ready upstream snapshot has no prepared candidate");
        }
        expected = get("PREPARED_HEAD");
        if get("GENERATION_REQUIRED") == "true" {
            if get("GENERATE") != "success" {
                return fail("Required artifact generation did not succeed");
            }
            if get("GENERATE_ELIGIBLE") == "false" {
                return result("pending", "Generation dependency quarantine");
            }
            if !sha(get("GENERATED_HEAD")) {
                return fail("Generation produced no candidate");
            }
            expected = get("GENERATED_HEAD");
        }
    }
    if get("VALIDATE") != "success" {
        return fail("Required validation did not succeed");
    }
    if !ready && get("CHECKED") == "false" && get("RELEASE_NEEDED") == "false" {
        return result("idle", "");
    }
    if get("CHECKED") != "true" {
        return fail("Required validation was not performed");
    }
    if get("ELIGIBLE") == "false" {
        return result("pending", "Validation dependency quarantine");
    }
    if !matches!(get("RUST"), "true" | "false")
        || ((get("RUST") == "true" || !get("RUST_TOOLCHAIN").is_empty())
            && get("ELIGIBLE") != "true")
    {
        return fail("Required dependency eligibility was not confirmed");
    }
    if !sha(expected) || get("VALIDATED_HEAD") != expected {
        return fail("Validation did not confirm the expected candidate revision");
    }
    if ready && get("PUBLISH") != "success" {
        return fail("Validated candidate was not published");
    }
    match get("RELEASE_NEEDED") {
        "true" if get("RELEASE") != "success" => {
            return fail("Required upstream release was not published");
        }
        "true" | "false" => (),
        _ => return fail("Release requirement was not determined"),
    }
    result("recovered", "")
}

pub fn execute() -> Result<(), Box<dyn Error>> {
    let run = serde_json::from_reader(io::stdin().lock())?;
    serde_json::to_writer(io::stdout().lock(), &assess(&run))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready() -> BTreeMap<String, String> {
        let mut run: BTreeMap<_, _> = [
            ("OBSERVE", "success"),
            ("STATUS", "ready"),
            ("PREPARE", "success"),
            ("PREPARE_CHANGED", "true"),
            ("GENERATION_REQUIRED", "false"),
            ("GENERATE", "skipped"),
            ("VALIDATE", "success"),
            ("CHECKED", "true"),
            ("RUST", "true"),
            ("ELIGIBLE", "true"),
            ("PUBLISH", "success"),
            ("RELEASE", "skipped"),
            ("RELEASE_NEEDED", "false"),
        ]
        .into_iter()
        .map(|(k, v)| (k.into(), v.into()))
        .collect();
        run.insert("BASE".into(), "a".repeat(40));
        run.insert("PREPARED_HEAD".into(), "b".repeat(40));
        run.insert("VALIDATED_HEAD".into(), "b".repeat(40));
        run
    }

    fn state(changes: &[(&str, &str)]) -> &'static str {
        let mut run = ready();
        run.extend(changes.iter().map(|(k, v)| ((*k).into(), (*v).into())));
        assess(&run).state
    }

    #[test]
    fn exact_publication_only() {
        assert_eq!(state(&[]), "recovered");
        for (key, value) in [
            ("PUBLISH", "skipped"),
            ("VALIDATED_HEAD", ""),
            ("VALIDATED_HEAD", &"a".repeat(40)),
            ("CHECKED", "false"),
            ("PREPARE_CHANGED", "false"),
            ("ELIGIBLE", ""),
            ("VALIDATE", "skipped"),
        ] {
            assert_eq!(state(&[(key, value)]), "failed", "{key}");
        }
    }

    #[test]
    fn quarantine_is_pending() {
        assert_eq!(
            state(&[
                ("STATUS", "quarantined"),
                ("PREPARE", "skipped"),
                ("VALIDATE", "skipped"),
                ("PUBLISH", "skipped")
            ]),
            "pending"
        );
        assert_eq!(
            state(&[
                ("ELIGIBLE", "false"),
                ("PUBLISH", "skipped"),
                ("VALIDATED_HEAD", "")
            ]),
            "pending"
        );
        assert_eq!(
            state(&[
                ("GENERATION_REQUIRED", "true"),
                ("GENERATE", "success"),
                ("GENERATE_ELIGIBLE", "false"),
                ("VALIDATE", "skipped"),
                ("PUBLISH", "skipped")
            ]),
            "pending"
        );
    }

    #[test]
    fn generated_artifacts_need_exact_validated_revision() {
        let generated = "c".repeat(40);
        let mut changes = vec![
            ("GENERATION_REQUIRED", "true"),
            ("GENERATE", "success"),
            ("GENERATED_HEAD", generated.as_str()),
            ("GENERATE_ELIGIBLE", "true"),
        ];
        assert_eq!(state(&changes), "failed");
        changes.push(("VALIDATED_HEAD", generated.as_str()));
        assert_eq!(state(&changes), "recovered");
        changes.push(("GENERATED_HEAD", ""));
        assert_eq!(state(&changes), "failed");
    }

    #[test]
    fn current_requires_validation_when_checking_or_releasing() {
        let base = "a".repeat(40);
        let current = [
            ("STATUS", "current"),
            ("PREPARE", "skipped"),
            ("VALIDATED_HEAD", base.as_str()),
            ("PUBLISH", "skipped"),
        ];
        assert_eq!(state(&current), "recovered");
        assert_eq!(
            state(&[current.as_slice(), &[("CHECKED", "false")]].concat()),
            "idle"
        );
        assert_eq!(
            state(
                &[
                    current.as_slice(),
                    &[("CHECKED", "false"), ("RELEASE_NEEDED", "true")]
                ]
                .concat()
            ),
            "failed"
        );
        assert_eq!(
            state(&[current.as_slice(), &[("RELEASE_NEEDED", "true")]].concat()),
            "failed"
        );
        assert_eq!(
            state(
                &[
                    current.as_slice(),
                    &[("RELEASE_NEEDED", "true"), ("RELEASE", "success")]
                ]
                .concat()
            ),
            "recovered"
        );
    }

    #[test]
    fn explicit_toolchain_requires_eligibility() {
        assert_eq!(state(&[("RUST", "false"), ("ELIGIBLE", "")]), "recovered");
        assert_eq!(
            state(&[
                ("RUST", "false"),
                ("ELIGIBLE", ""),
                ("RUST_TOOLCHAIN", "repository")
            ]),
            "failed"
        );
    }

    #[test]
    fn failed_or_cancelled_stage_is_never_green() {
        for stage in [
            "OBSERVE", "PREPARE", "GENERATE", "VALIDATE", "PUBLISH", "RELEASE",
        ] {
            for status in ["failure", "cancelled"] {
                assert_eq!(state(&[(stage, status)]), "failed");
            }
        }
        assert_eq!(state(&[("STATUS", "")]), "failed");
    }
}
