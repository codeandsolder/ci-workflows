//! Pure policy for the upstream tracker. Git ancestry and API facts are supplied
//! by the host; the guest has no process or network authority.
use crate::calendar;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{cmp::Ordering, collections::BTreeSet, error::Error, io};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const DAY: u64 = 86_400_000;
const QUARANTINE: u64 = 3 * DAY;
const CHECKPOINT: &str = ".github/upstream-reconciliation/reviewed-source-sha";

fn sha(s: &str) -> bool {
    s.len() == 40
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn ci_path(path: &str) -> Result<bool> {
    if path == CHECKPOINT {
        return Ok(false);
    }
    let scoped = Regex::new(
        r"^(?:(?:\.github|\.circleci|\.buildkite|\.ci|ci|\.gitlab|\.woodpecker)(?:/|$)|\.cargo/config(?:\.toml)?$|scripts/ci(?:[/._-]|$))",
    )?;
    let root = Regex::new(
        r"^(?:\.gitlab-ci\.ya?ml|\.travis\.yml|\.drone\.yml|\.woodpecker\.ya?ml|appveyor\.ya?ml|azure-pipelines(?:[.-][^/]*)?\.ya?ml|bitbucket-pipelines\.ya?ml|Jenkinsfile(?:\.[^/]*)?|buildspec\.ya?ml|rust-toolchain(?:\.toml)?|\.?clippy\.toml|\.?rustfmt\.toml|deny\.toml|renovate\.json5?|\.renovaterc(?:\.json5?)?)$",
    )?;
    Ok(scoped.is_match(path) || root.is_match(path))
}

fn ci_paths(paths: Vec<String>) -> Result<Vec<String>> {
    paths
        .into_iter()
        .filter_map(|path| match ci_path(&path) {
            Ok(true) => Some(Ok(path)),
            Ok(false) => None,
            Err(e) => Some(Err(e)),
        })
        .collect()
}

fn generated_paths(input: &str) -> Result<Vec<String>> {
    let mut seen = BTreeSet::new();
    let valid = Regex::new(r"^[a-zA-Z0-9_.-]+(?:/[a-zA-Z0-9_.-]+)*$")?;
    let mut paths = Vec::new();
    for path in input.split_whitespace() {
        if !seen.insert(path) {
            return Err("Duplicate generated paths".into());
        }
        if !valid.is_match(path)
            || path
                .split('/')
                .any(|p| matches!(p.to_ascii_lowercase().as_str(), "." | ".." | ".git"))
            || ci_path(path)?
            || path == CHECKPOINT
        {
            return Err(format!("Invalid generated path: {path}").into());
        }
        paths.push(path.to_owned());
    }
    Ok(paths)
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Observation {
    sha: String,
    first_observed: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    release_tag: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct Attempt {
    id: u64,
    attempt: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct State {
    source: String,
    last_attempt: u64,
    observations: Vec<Observation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    attempt_run: Option<Attempt>,
}

#[derive(Deserialize)]
struct Request {
    previous: Option<State>,
    source: String,
    now: u64,
    #[serde(default)]
    attempt: Option<Attempt>,
    #[serde(default)]
    tip: Option<String>,
    #[serde(default)]
    release_tag: Option<String>,
    #[serde(default)]
    retained: Vec<Observation>,
}

fn check_state(state: &State) -> Result<()> {
    if state.source.is_empty()
        || state
            .observations
            .iter()
            .any(|o| !sha(&o.sha) || o.first_observed > state.last_attempt)
        || state
            .attempt_run
            .as_ref()
            .is_some_and(|a| a.id == 0 || a.attempt == 0)
    {
        return Err("Invalid upstream observation state".into());
    }
    Ok(())
}

fn prior(req: &Request) -> Result<Option<&State>> {
    if let Some(state) = &req.previous {
        check_state(state)?;
    }
    if req.source.is_empty()
        || req
            .attempt
            .as_ref()
            .is_some_and(|a| a.id == 0 || a.attempt == 0)
    {
        return Err("Invalid observation source or attempt".into());
    }
    let previous = req.previous.as_ref().filter(|s| s.source == req.source);
    if previous.is_some_and(|s| s.last_attempt > req.now) {
        return Err("Observation clock moved backwards".into());
    }
    Ok(previous)
}

fn claim(req: &Request) -> Result<Value> {
    let previous = prior(req)?;
    if previous.is_some_and(|s| s.last_attempt / DAY == req.now / DAY) {
        return Ok(json!({"skipped":true}));
    }
    Ok(json!({"skipped":false,"state": State {
        source: req.source.clone(), last_attempt: req.now,
        observations: previous.map_or_else(Vec::new, |s| s.observations.clone()),
        attempt_run: req.attempt.clone(),
    }}))
}

fn plan(req: &Request) -> Result<Value> {
    let previous = prior(req)?;
    let tip = req
        .tip
        .as_deref()
        .filter(|s| sha(s))
        .ok_or("Invalid upstream tip")?;
    if previous.is_some_and(|s| s.last_attempt / DAY == req.now / DAY) {
        return Ok(json!({"skipped":true}));
    }
    // Host evidence may only remove observations, never fabricate or reorder them.
    let original = previous.map_or(&[][..], |s| s.observations.as_slice());
    let mut original = original.iter();
    for retained in &req.retained {
        if !original.any(|o| o == retained) {
            return Err("Invalid retained observation evidence".into());
        }
    }
    let mut observations = req.retained.clone();
    if !observations
        .iter()
        .any(|o| o.sha == tip && o.release_tag == req.release_tag)
    {
        observations.push(Observation {
            sha: tip.to_owned(),
            first_observed: req.now,
            release_tag: req.release_tag.clone(),
        });
    }
    let eligible = observations
        .iter()
        .rposition(|o| req.now - o.first_observed >= QUARANTINE);
    let (selected, tag) = eligible.map_or((None, None), |i| {
        (
            Some(observations[i].sha.clone()),
            observations[i].release_tag.clone(),
        )
    });
    if let Some(i) = eligible {
        observations.drain(..i);
    }
    Ok(
        json!({"skipped":false,"eligible": selected,"eligibleTag":tag,"state": State {
            source: req.source.clone(), last_attempt: req.now, observations, attempt_run: req.attempt.clone(),
        }}),
    )
}

fn version(tag: &str, prefix: &str) -> Option<String> {
    let version = tag.strip_prefix(prefix)?;
    let parts: Vec<_> = version.split('.').collect();
    (parts.len() == 3
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.bytes().all(|b| b.is_ascii_digit())
                && (*p == "0" || !p.starts_with('0'))
        }))
    .then(|| version.to_owned())
}

fn version_cmp(a: &str, b: &str) -> Ordering {
    a.split('.')
        .zip(b.split('.'))
        .map(|(x, y)| x.len().cmp(&y.len()).then_with(|| x.cmp(y)))
        .find(|o| *o != Ordering::Equal)
        .unwrap_or(Ordering::Equal)
}

fn stable_releases(input: &Value) -> Result<Vec<String>> {
    let prefix = input["prefix"].as_str().ok_or("Missing release prefix")?;
    if prefix.is_empty()
        || !prefix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        return Err("Invalid upstream release prefix".into());
    }
    let now = input["now"]
        .as_i64()
        .ok_or("Missing release observation time")?;
    let releases = input["releases"]
        .as_array()
        .ok_or("Invalid release inventory")?;
    let mut stable = Vec::new();
    for release in releases {
        if release["draft"].as_bool() != Some(false)
            || release["prerelease"].as_bool() != Some(false)
        {
            continue;
        }
        let Some(tag) = release["tag_name"].as_str() else {
            continue;
        };
        let Some(ver) = version(tag, prefix) else {
            continue;
        };
        let Some(published) = release["published_at"].as_str() else {
            continue;
        };
        if calendar::timestamp_ms(published).is_ok_and(|t| t <= now) {
            stable.push((tag.to_owned(), ver));
        }
    }
    stable.sort_by(|(_, a), (_, b)| version_cmp(b, a));
    Ok(stable.into_iter().map(|(tag, _)| tag).collect())
}

pub fn execute(policy: &str) -> Result<()> {
    let input: Value = serde_json::from_reader(io::stdin().lock())?;
    let output = match policy {
        "upstream-ci-paths" => json!(ci_paths(serde_json::from_value(input)?)?),
        "upstream-generated-paths" => json!(generated_paths(
            input
                .as_str()
                .ok_or("Expected generated path specification")?
        )?),
        "upstream-claim" => claim(&serde_json::from_value(input)?)?,
        "upstream-observation" => plan(&serde_json::from_value(input)?)?,
        "upstream-releases" => json!(stable_releases(&input)?),
        _ => return Err("Unknown upstream policy".into()),
    };
    serde_json::to_writer(io::stdout().lock(), &output)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reviewed_ci_surfaces() -> Result<()> {
        let paths = [
            ".github/workflows/build.yml",
            ".github/actions/composite/action.yml",
            ".github/scripts/validate.sh",
            ".github/dependabot.yml",
            ".circleci/config.yml",
            ".buildkite/pipeline.yaml",
            ".ci/lint",
            "ci/generate.py",
            "scripts/ci-check.sh",
            "scripts/ci/test.rs",
            ".gitlab-ci.yml",
            ".travis.yml",
            ".drone.yml",
            "Jenkinsfile",
            "azure-pipelines.yml",
            "bitbucket-pipelines.yml",
            "rust-toolchain.toml",
            ".cargo/config.toml",
            "clippy.toml",
            "renovate.json",
            ".renovaterc.json",
        ];
        for path in paths {
            assert!(ci_path(path)?, "{path}");
        }
        for path in [
            "src/lib.rs",
            "tests/ci_related.rs",
            "Cargo.lock",
            "Cargo.toml",
            "README.md",
            "scripts/build.sh",
            "src/ci.rs",
            "src/scripts/ci.sh",
            CHECKPOINT,
        ] {
            assert!(!ci_path(path)?, "{path}");
        }
        assert_eq!(
            generated_paths("artifact.bin src/generated.rs")?,
            ["artifact.bin", "src/generated.rs"]
        );
        for bad in [
            "a a",
            "../a",
            "a/.git/x",
            ".github/x",
            CHECKPOINT,
            "/absolute",
        ] {
            assert!(generated_paths(bad).is_err());
        }
        Ok(())
    }

    fn observe(
        previous: Value,
        source: &str,
        tip: &str,
        now: u64,
        retained: Value,
        tag: Option<&str>,
    ) -> Result<Value> {
        plan(&serde_json::from_value(
            json!({"previous":previous,"source":source,"tip":tip,"now":now,"retained":retained,"release_tag":tag}),
        )?)
    }

    #[test]
    fn exact_age_and_same_day_suppression() -> Result<()> {
        let start = 20 * DAY;
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        let c = "c".repeat(40);
        let first = observe(Value::Null, "owner/repo:main", &a, start, json!([]), None)?;
        assert!(first["eligible"].is_null());
        let duplicate = observe(
            first["state"].clone(),
            "owner/repo:main",
            &b,
            start + 1000,
            first["state"]["observations"].clone(),
            None,
        )?;
        assert_eq!(duplicate, json!({"skipped":true}));
        let second = observe(
            first["state"].clone(),
            "owner/repo:main",
            &b,
            start + DAY,
            first["state"]["observations"].clone(),
            None,
        )?;
        let third = observe(
            second["state"].clone(),
            "owner/repo:main",
            &c,
            start + 2 * DAY,
            second["state"]["observations"].clone(),
            None,
        )?;
        for (elapsed, expected) in [
            (QUARANTINE - 1, Value::Null),
            (QUARANTINE, json!(a)),
            (4 * DAY, json!(b)),
        ] {
            let next = observe(
                third["state"].clone(),
                "owner/repo:main",
                &c,
                start + elapsed,
                third["state"]["observations"].clone(),
                None,
            )?;
            assert_eq!(next["eligible"], expected);
        }
        Ok(())
    }

    #[test]
    fn force_push_retag_and_source_change_reset_age() -> Result<()> {
        let start = 20 * DAY;
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        let first = observe(
            Value::Null,
            "source",
            &a,
            start,
            json!([]),
            Some("crate-v1.0.0"),
        )?;
        let moved = observe(
            first["state"].clone(),
            "source",
            &b,
            start + QUARANTINE,
            json!([]),
            Some("crate-v1.0.0"),
        )?;
        assert!(moved["eligible"].is_null());
        let mature = observe(
            moved["state"].clone(),
            "source",
            &b,
            start + 2 * QUARANTINE,
            moved["state"]["observations"].clone(),
            Some("crate-v1.0.0"),
        )?;
        assert_eq!(mature["eligible"], b);
        assert_eq!(mature["eligibleTag"], "crate-v1.0.0");
        let restored = observe(
            moved["state"].clone(),
            "source",
            &a,
            start + 4 * DAY,
            json!([]),
            Some("crate-v1.0.0"),
        )?;
        assert!(restored["eligible"].is_null());
        assert_eq!(
            restored["state"]["observations"][0]["firstObserved"],
            start + 4 * DAY
        );
        assert!(
            observe(
                first["state"].clone(),
                "other",
                &a,
                start + 10 * DAY,
                json!([]),
                None
            )?["eligible"]
                .is_null()
        );
        assert!(
            observe(
                first["state"].clone(),
                "source",
                &a,
                start - 1,
                json!([]),
                None
            )
            .is_err()
        );
        let next = observe(
            first["state"].clone(),
            "source",
            &b,
            start + QUARANTINE,
            first["state"]["observations"].clone(),
            Some("crate-v1.1.0"),
        )?;
        assert_eq!(next["eligible"], a);
        assert_eq!(next["eligibleTag"], "crate-v1.0.0");
        Ok(())
    }

    #[test]
    fn release_series_filters_and_orders() -> Result<()> {
        let tags = [
            "v99.0.0",
            "crate-v7.9.1",
            "crate-v7.10.0",
            "crate-v10.0.0-rc.1",
            "crate-v07.0.0",
        ];
        let mut releases: Vec<_> = tags.iter().map(|tag| json!({"tag_name":tag,"draft":false,"prerelease":false,"published_at":"2026-11-22T00:00:00Z"})).collect();
        releases.extend([json!({"tag_name":"crate-v8.0.0","draft":true,"prerelease":false,"published_at":"2026-11-22T00:00:00Z"}),json!({"tag_name":"crate-v9.0.0","draft":false,"prerelease":true,"published_at":"2026-11-22T00:00:00Z"}),json!({"tag_name":"crate-v11.0.0","draft":false,"prerelease":false,"published_at":"2026-11-22T00:00:00.001Z"})]);
        assert_eq!(
            stable_releases(
                &json!({"prefix":"crate-v","now":calendar::timestamp_ms("2026-11-22T00:00:00Z")?,"releases":releases})
            )?,
            ["crate-v7.10.0", "crate-v7.9.1"]
        );
        Ok(())
    }
}
