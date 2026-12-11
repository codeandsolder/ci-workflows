//! Fleet-specific Renovate invariants independent of upstream schema validation.
//! In particular, registry age policy must be determined by source, not owner.
use serde_json::{Value, json};
use std::{error::Error, fs, path::Path};
type Result<T> = std::result::Result<T, Box<dyn Error>>;
const TRUST: &str = "github>codeandsolder/ci-workflows:renovate-ci-trust-root";
const FLEET: &str = "github>codeandsolder/ci-workflows:renovate-fleet";

fn require(ok: bool, description: &str) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(format!("Renovate invariant failed: {description}").into())
    }
}
fn fields(value: &Value, expected: &Value, description: &str) -> Result<()> {
    let map = expected.as_object().ok_or("Invalid policy assertion")?;
    for (key, wanted) in map {
        require(
            value.get(key) == Some(wanted),
            &format!("{description}.{key}"),
        )?;
    }
    Ok(())
}
fn array<'a>(value: &'a Value, key: &str) -> Result<&'a [Value]> {
    value[key]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| format!("Missing Renovate array {key}").into())
}
fn absent(value: &Value, keys: &[&str], description: &str) -> Result<()> {
    for key in keys {
        require(
            value.get(*key).is_none(),
            &format!("{description}: unexpected {key}"),
        )?;
    }
    Ok(())
}
fn index(rules: &[Value], slug: &str) -> Result<usize> {
    let mut found = rules
        .iter()
        .enumerate()
        .filter(|(_, r)| r["groupSlug"] == slug);
    let (index, _) = found
        .next()
        .ok_or_else(|| format!("Missing Renovate group {slug}"))?;
    require(
        found.next().is_none(),
        &format!("Unique Renovate group {slug}"),
    )?;
    Ok(index)
}
fn base(fleet: &Value, trust: &Value, provider: &Value) -> Result<()> {
    require(
        array(fleet, "extends")?.contains(&json!(TRUST)),
        "fleet trust preset",
    )?;
    fields(provider, &json!({"extends":[FLEET]}), "provider")?;
    fields(
        fleet,
        &json!({
            "automerge":true,"automergeType":"pr","platformAutomerge":false,
            "osvVulnerabilityAlerts":true,"ignoreTests":false,"minimumReleaseAge":null,
            "cargo":{"minimumReleaseAgePackageManagerSync":true,"minimumReleaseAgePackageManager":"3 days"},
            "internalChecksFilter":"strict","prHourlyLimit":1,"commitHourlyLimit":1,"rebaseWhen":"auto","prConcurrentLimit":6,
        }),
        "fleet",
    )?;
    fields(
        &fleet["vulnerabilityAlerts"],
        &json!({"automerge":true,"automergeType":"pr","minimumReleaseAge":null,"rangeStrategy":"update-lockfile"}),
        "security updates",
    )?;
    fields(
        &fleet["lockFileMaintenance"],
        &json!({"automerge":true}),
        "lockfile maintenance",
    )?;
    fields(
        trust,
        &json!({"platformAutomerge":false,"ignoreTests":false}),
        "trust",
    )?;
    absent(
        fleet,
        &[
            "minimumReleaseAgePackageManagerSync",
            "minimumReleaseAgePackageManager",
            "minimumReleaseAgeBehaviour",
        ],
        "scope resolver age to Cargo",
    )?;
    require(
        fleet
            .get("customManagers")
            .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty)),
        "one native compiler pin extractor",
    )?;
    let rules = array(provider, "packageRules")?;
    let strict = rules.first().ok_or("Missing provider strict policy rule")?;
    fields(
        strict,
        &json!({"matchManagers":["github-actions","custom.regex"],"groupSlug":"published-strict-policy","automerge":true}),
        "strict policy pin group",
    )?;
    require(
        strict["enabled"] != false,
        "strict policy pin updates enabled",
    )?;
    require(
        rules.get(1)
            == Some(&json!({
                "description":"Keep all provider self-pins on the manually advanced ci-for-ci branch in one CI-gated Renovate PR.",
                "matchManagers":["github-actions"],"matchPackageNames":[r"/^codeandsolder\/ci-workflows(?:\/|$)/"],
                "matchUpdateTypes":["digest","pinDigest"],"groupName":"Provider CI self-pins","groupSlug":"provider-ci-self-pins",
                "automerge":true,"automergeType":"pr"
            })),
        "provider self-pin group",
    )?;
    let first = first_party_rule(trust)?;
    fields(
        first,
        &json!({"automerge":true,"matchUpdateTypes":["digest","pinDigest"],"matchManagers":["github-actions","custom.regex"]}),
        "trust first-party digest updates",
    )?;
    let managers = array(trust, "customManagers")?;
    require(
        managers.len() == 1 && managers[0]["datasourceTemplate"] == "github-digest",
        "trust digest extractor",
    )
}
fn first_party_rule(trust: &Value) -> Result<&Value> {
    array(trust, "packageRules")?
        .iter()
        .find(|r| {
            r["matchPackageNames"].as_array().is_some_and(|p| {
                p.iter()
                    .any(|v| v.as_str().is_some_and(|s| s.contains("ci-workflows")))
            })
        })
        .ok_or_else(|| "Missing first-party trust rule".into())
}
fn regex_pattern(value: &Value) -> Result<regex::Regex> {
    let value = value
        .as_str()
        .and_then(|v| v.strip_prefix('/'))
        .and_then(|v| v.strip_suffix('/'))
        .ok_or("Expected delimited Renovate regular expression")?;
    Ok(regex::Regex::new(value)?)
}
fn source_groups(rules: &[Value], ordinary_end: usize) -> Result<()> {
    let groups = [
        ("btls-fast", "btls-git-family"),
        ("wreq-exp", "wreq-git-family"),
        ("quiescence", "quiescence-git-family"),
        ("quiche-fast", "quiche-git-family"),
        ("hayro", "hayro-git-family"),
        ("ngspice-rs-preprocess", "spice-preprocess-git-family"),
    ];
    for (repo, slug) in groups {
        let at = index(rules, slug)?;
        let rule = &rules[at];
        fields(
            rule,
            &json!({"matchManagers":["cargo"],"matchDatasources":["git-refs"],"matchUpdateTypes":["digest"]}),
            slug,
        )?;
        absent(rule, &["automerge", "enabled"], slug)?;
        require(at < ordinary_end, "source grouping before age rules")?;
        let pattern = regex_pattern(&rule["matchPackageNames"][0])?;
        for suffix in ["", ".git"] {
            require(
                pattern.is_match(&format!("https://github.com/codeandsolder/{repo}{suffix}")),
                slug,
            )?;
        }
        require(
            !pattern.is_match(&format!("https://github.com/another-owner/{repo}.git")),
            slug,
        )?;
        for (other, _) in groups {
            if other != repo {
                require(
                    !pattern.is_match(&format!("https://github.com/codeandsolder/{other}.git")),
                    slug,
                )?;
            }
        }
    }
    let stable = index(rules, "routine-stable-cargo")?;
    fields(
        &rules[stable],
        &json!({"matchManagers":["cargo"],"matchUpdateTypes":["minor","patch"],"matchCurrentVersion":r"!/^0\./"}),
        "stable cargo group",
    )?;
    absent(&rules[stable], &["automerge"], "stable cargo group")?;
    let yaml = index(rules, "saphyr-yaml-family")?;
    fields(
        &rules[yaml],
        &json!({"matchManagers":["cargo"],"matchDatasources":["crate"],"matchPackageNames":["saphyr","saphyr-parser"]}),
        "YAML family group",
    )?;
    absent(&rules[yaml], &["automerge", "enabled"], "YAML family group")?;
    require(
        stable < ordinary_end && yaml < ordinary_end,
        "ordinary groups precede age rules",
    )
}
fn age_rules(fleet: &Value, trust: &Value) -> Result<()> {
    let rules = array(fleet, "packageRules")?;
    let ordinary_end = rules
        .len()
        .checked_sub(3)
        .ok_or("Missing final release-age rules")?;
    let (ordinary, age) = rules.split_at(ordinary_end);
    let [no_age, external, nightly] = age else {
        return Err("Missing final source-based age rules".into());
    };
    fields(
        no_age,
        &json!({"matchPackageNames":["/.*/"],"minimumReleaseAge":null,"minimumReleaseAgeBuffer":null,"automerge":true,"automergeType":"pr"}),
        "default source age",
    )?;
    fields(
        external,
        &json!({"matchManagers":["cargo"],"matchDatasources":["crate"],"minimumReleaseAge":"3 days","minimumReleaseAgeBehaviour":"timestamp-required"}),
        "external registry age",
    )?;
    absent(
        external,
        &["matchSourceUrls", "matchPackageNames"],
        "registry age cannot be waived by claimed crate ownership",
    )?;
    for rule in ordinary.iter().chain(array(trust, "packageRules")?) {
        absent(
            rule,
            &["minimumReleaseAge"],
            "age policy belongs in final source rules",
        )?;
    }
    for rule in rules {
        require(
            rule["automerge"] != false && rule["dependencyDashboardApproval"] != true,
            "no update-type automerge/approval exclusions",
        )?;
    }
    source_groups(rules, ordinary_end)?;
    fields(
        nightly,
        &json!({"groupSlug":"pinned-rust-nightly","matchDepNames":["rust"],"matchDatasources":["rust-version"],"matchManagers":["rust-toolchain"],"matchFileNames":[r"/^rust-toolchain\.toml$/"],"schedule":["* * * * 1"],"timezone":"Etc/UTC","updateNotScheduled":false,"minimumReleaseAge":"4 days","minimumReleaseAgeBehaviour":"timestamp-required","ignoreUnstable":false}),
        "dated nightly group",
    )?;
    absent(nightly, &["automerge", "automergeType"], "nightly group")?;
    require(
        nightly["enabled"] != false && nightly["allowedVersions"] == nightly["matchCurrentValue"],
        "dated nightly selection",
    )?;
    let pattern = regex_pattern(&nightly["matchCurrentValue"])?;
    require(
        pattern.is_match("nightly-2026-11-19")
            && [
                "stable",
                "nightly",
                "1.100.0",
                "nightly-2026-11-19-x86_64-unknown-linux-gnu",
            ]
            .iter()
            .all(|v| !pattern.is_match(v)),
        "exact dated nightly values",
    )
}
fn fork(upstream: &Value, trust: &Value, native: &Value) -> Result<()> {
    fields(
        upstream,
        &json!({"extends":[TRUST],"forkProcessing":"enabled","automerge":true,"automergeType":"pr","enabledManagers":["github-actions"],"rebaseWhen":"auto","prConcurrentLimit":1}),
        "upstream patch-fork",
    )?;
    absent(upstream, &["lockFileMaintenance"], "upstream patch-fork")?;
    let [exclusion] = array(upstream, "packageRules")? else {
        return Err("Expected one fork exclusion rule".into());
    };
    let patterns = array(first_party_rule(trust)?, "matchPackageNames")?
        .iter()
        .map(|v| {
            v.as_str()
                .map(|p| format!("!{p}"))
                .ok_or("Invalid trust pattern")
        })
        .collect::<std::result::Result<Vec<_>, _>>()?;
    fields(
        exclusion,
        &json!({"matchPackageNames":patterns,"enabled":false}),
        "upstream fork exclusions",
    )?;
    let mut actual = native
        .as_object()
        .cloned()
        .ok_or("Invalid native automerge preset")?;
    actual.remove("$schema");
    actual.remove("description");
    require(
        Value::Object(actual)
            == json!({"platformAutomerge":true,"automergeType":"pr","ignoreTests":false}),
        "native preset changes only merge transport",
    )
}
fn read(root: &Path, path: &str) -> Result<Value> {
    Ok(serde_json::from_slice(&fs::read(root.join(path))?)?)
}
pub fn execute(root: &Path) -> Result<()> {
    let fleet = read(root, "renovate-fleet.json")?;
    let trust = read(root, "renovate-ci-trust-root.json")?;
    let provider = read(root, "renovate.json")?;
    base(&fleet, &trust, &provider)?;
    age_rules(&fleet, &trust)?;
    fork(
        &read(root, "renovate-upstream-fork.json")?,
        &trust,
        &read(root, "renovate-native-automerge.json")?,
    )?;
    require(
        !fs::read_to_string(root.join(".github/workflows/cargo-release-quarantine.yml"))?
            .contains("github.repository_owner"),
        "registry age cannot be waived by caller owner",
    )?;
    println!("Shared fleet Renovate configuration and trust-root precedence invariants: PASS");
    println!("Upstream patch-fork and native automerge preset scope: PASS");
    Ok(())
}
