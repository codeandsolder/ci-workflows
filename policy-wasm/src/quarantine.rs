//! Cargo release-age policy, independent of Git, network and host clocks.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
struct Package {
    name: String,
    version: String,
    source: String,
}

#[derive(Deserialize)]
struct LockPackage {
    name: String,
    version: String,
    source: Option<String>,
}

#[derive(Deserialize)]
struct Lock {
    #[serde(default)]
    package: Vec<LockPackage>,
}

#[derive(Deserialize)]
struct RemovedManifest {
    manifest: String,
    workspace_lock: Option<String>,
    members: Vec<String>,
}

#[derive(Deserialize)]
struct Diff {
    selector: String,
    before: BTreeMap<String, String>,
    after: BTreeMap<String, String>,
    removed_manifests: BTreeMap<String, RemovedManifest>,
}

impl Diff {
    fn introduced(self) -> Result<Vec<Package>, Box<dyn std::error::Error>> {
        for removed in self
            .before
            .keys()
            .filter(|path| !self.after.contains_key(*path))
        {
            if self.selector != "auto" {
                return Err(format!(
                    "explicitly selected lockfile {removed} was removed from this revision"
                )
                .into());
            }
            if let Some(entry) = self.removed_manifests.get(removed)
                && !(entry
                    .workspace_lock
                    .as_ref()
                    .is_some_and(|lock| self.after.contains_key(lock))
                    && entry.members.contains(&entry.manifest))
            {
                return Err(format!("tracked lockfile {removed} was removed but workspace manifest {} still exists; restore the lockfile or remove the workspace explicitly, or integrate it into a workspace with a tracked lockfile", entry.manifest).into());
            }
        }
        let before = registry_packages(&self.before)?;
        let after = registry_packages(&self.after)?;
        Ok(after.difference(&before).cloned().collect())
    }
}

fn registry_packages(
    files: &BTreeMap<String, String>,
) -> Result<BTreeSet<Package>, Box<dyn std::error::Error>> {
    let mut result = BTreeSet::new();
    for (path, content) in files {
        let lock: Lock =
            toml::from_str(content).map_err(|error| format!("invalid lockfile {path}: {error}"))?;
        for pkg in lock.package {
            if let Some(source) = pkg.source
                && source.starts_with("registry+")
                && (source.contains("crates.io-index") || source.contains("index.crates.io"))
            {
                result.insert(Package {
                    name: pkg.name,
                    version: pkg.version,
                    source,
                });
            }
        }
    }
    Ok(result)
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Publication {
    Found { time_ms: i64, timestamp: String },
    Missing,
    Failed { message: String },
}

#[derive(Deserialize)]
struct Age {
    now_ms: i64,
    hours: u64,
    packages: Vec<Package>,
    publications: BTreeMap<String, BTreeMap<String, Publication>>,
}

impl Age {
    fn issues(&self) -> Vec<String> {
        let cutoff = i128::from(self.now_ms) - i128::from(self.hours) * 3_600_000;
        self.packages
            .iter()
            .filter_map(|pkg| {
                let publication = self
                    .publications
                    .get(&pkg.name)
                    .and_then(|versions| versions.get(&pkg.version));
                let reason = match publication {
                    Some(Publication::Found { time_ms, .. }) if i128::from(*time_ms) <= cutoff => {
                        return None;
                    }
                    Some(Publication::Found { timestamp, .. }) => {
                        format!("published {timestamp}, younger than {}h", self.hours)
                    }
                    Some(Publication::Failed { message }) => {
                        format!("crates.io lookup failed: {message}")
                    }
                    None | Some(Publication::Missing) => {
                        "missing authoritative crates.io publication time".into()
                    }
                };
                Some(format!("{} {}: {reason}", pkg.name, pkg.version))
            })
            .collect()
    }
}

// OSV's exact-version batch queries are authoritative for affectedness. An
// exemption additionally requires a published fixed SemVer boundary and the
// removal of every affected version of that crate from the candidate graph.
#[derive(Deserialize)]
struct SecurityInput {
    workspaces: Vec<SecurityWorkspace>,
    young: Vec<Package>,
    matches: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    package_matches: BTreeMap<String, Vec<String>>,
    advisories: BTreeMap<String, OsvAdvisory>,
}

#[derive(Deserialize, Serialize)]
struct SecurityWorkspace {
    new_lock: bool,
    before: Vec<Package>,
    after: Vec<Package>,
}

#[derive(Deserialize)]
struct OsvAdvisory {
    id: String,
    withdrawn: Option<String>,
    affected: Vec<OsvAffected>,
}

#[derive(Deserialize)]
struct OsvAffected {
    package: OsvPackage,
    ranges: Vec<OsvRange>,
    database_specific: Option<OsvDatabase>,
}

#[derive(Deserialize)]
struct OsvPackage {
    name: String,
    ecosystem: String,
}

#[derive(Deserialize)]
struct OsvDatabase {
    informational: Option<String>,
}

#[derive(Deserialize)]
struct OsvRange {
    #[serde(rename = "type")]
    kind: String,
    events: Vec<OsvEvent>,
}

#[derive(Deserialize)]
struct OsvEvent {
    introduced: Option<String>,
    fixed: Option<String>,
}

#[derive(Debug, Serialize)]
struct Exemption {
    package: Package,
    advisories: BTreeSet<String>,
}

impl SecurityInput {
    fn ids(&self, pkg: &Package) -> Option<&[String]> {
        self.matches
            .get(&pkg.name)?
            .get(&pkg.version)
            .map(Vec::as_slice)
    }

    fn affected(&self, pkg: &Package, id: &str) -> Option<&OsvAffected> {
        let advisory = self.advisories.get(id)?;
        if advisory.id != id || advisory.withdrawn.is_some() {
            return None;
        }
        advisory.affected.iter().find(|affected| {
            affected.package.name == pkg.name && affected.package.ecosystem == "crates.io"
        })
    }

    // A first lockfile has no affected predecessor to compare against. Only
    // accept an exact, published security-fix boundary advertised by OSV,
    // not arbitrary later releases. All exact-version checks still apply.
    fn first_lock_fixes(
        &self,
        pkg: &Package,
        version: &semver::Version,
        workspace: &SecurityWorkspace,
    ) -> BTreeSet<String> {
        self.package_matches
            .get(&pkg.name)
            .into_iter()
            .flatten()
            .filter(|id| {
                let Some(affected) = self.affected(pkg, id) else {
                    return false;
                };
                if affected
                    .database_specific
                    .as_ref()
                    .and_then(|db| db.informational.as_ref())
                    .is_some()
                    || workspace
                        .after
                        .iter()
                        .filter(|other| other.name == pkg.name)
                        .any(|other| self.ids(other).is_none_or(|ids| ids.contains(id)))
                {
                    return false;
                }
                affected
                    .ranges
                    .iter()
                    .filter(|range| range.kind == "SEMVER")
                    .any(|range| {
                        let mut vulnerable_before = false;
                        for event in &range.events {
                            if let Some(introduced) = &event.introduced {
                                vulnerable_before = introduced == "0"
                                    || semver::Version::parse(introduced)
                                        .is_ok_and(|start| start < *version);
                            }
                            if let Some(fixed) = &event.fixed {
                                if vulnerable_before
                                    && semver::Version::parse(fixed)
                                        .is_ok_and(|boundary| boundary == *version)
                                {
                                    return true;
                                }
                                vulnerable_before = false;
                            }
                        }
                        false
                    })
            })
            .cloned()
            .collect()
    }

    fn exemptions(&self) -> Vec<Exemption> {
        self.young
            .iter()
            .filter_map(|pkg| {
                // Missing/malformed results never authorize an exemption. Require
                // the candidate to have no unresolved security findings of its own.
                let new = semver::Version::parse(&pkg.version).ok()?;
                for id in self.ids(pkg)? {
                    let affected = self.affected(pkg, id)?;
                    affected
                        .database_specific
                        .as_ref()?
                        .informational
                        .as_ref()?;
                }
                let mut fixed = BTreeSet::new();
                // Each independently resolved lockfile owns its own version
                // transition. A separate workspace still awaiting remediation
                // must not delay a verified fix in this one.
                for workspace in self.workspaces.iter().filter(|workspace| {
                    workspace.after.contains(pkg) && !workspace.before.contains(pkg)
                }) {
                    if workspace.new_lock {
                        fixed.extend(self.first_lock_fixes(pkg, &new, workspace));
                    }
                    for old in workspace.before.iter().filter(|old| {
                        old.name == pkg.name
                            && old.source == pkg.source
                            && !workspace.after.contains(old)
                    }) {
                        let old_version = semver::Version::parse(&old.version).ok()?;
                        for id in self.ids(old)? {
                            let affected = self.affected(old, id)?;
                            if affected
                                .database_specific
                                .as_ref()
                                .and_then(|db| db.informational.as_ref())
                                .is_some()
                            {
                                continue;
                            }
                            if workspace
                                .after
                                .iter()
                                .filter(|other| other.name == pkg.name)
                                .any(|other| self.ids(other).is_none_or(|ids| ids.contains(id)))
                            {
                                continue;
                            }
                            if affected
                                .ranges
                                .iter()
                                .filter(|range| range.kind == "SEMVER")
                                .flat_map(|range| &range.events)
                                .filter_map(|event| event.fixed.as_ref())
                                .filter_map(|version| semver::Version::parse(version).ok())
                                .any(|boundary| old_version < boundary && boundary <= new)
                            {
                                fixed.insert(id.clone());
                            }
                        }
                    }
                }
                (!fixed.is_empty()).then(|| Exemption {
                    package: pkg.clone(),
                    advisories: fixed,
                })
            })
            .collect()
    }
}

#[derive(Deserialize)]
struct PublicationInput {
    packages: Vec<Package>,
    now_ms: i64,
    hours: u64,
    responses: BTreeMap<String, serde_json::Value>,
}

fn publication_record(response: Option<&serde_json::Value>, version: &str) -> serde_json::Value {
    use serde_json::json;
    let Some(versions) = response.and_then(|v| v["versions"].as_array()) else {
        return json!({"kind":"failed","message":response.and_then(|v|v["error"].as_str()).unwrap_or("invalid crates.io response")});
    };
    let mut matching = versions.iter().filter(|v| v["num"] == version);
    let Some(record) = matching.next() else {
        return json!({"kind":"missing"});
    };
    if matching.next().is_some() {
        return json!({"kind":"failed","message":"duplicate publication version"});
    }
    let Some(timestamp) = record["created_at"].as_str() else {
        return json!({"kind":"missing"});
    };
    crate::calendar::timestamp_ms(timestamp).map_or_else(
        |_| json!({"kind":"failed","message":"invalid publication timestamp"}),
        |time_ms| json!({"kind":"found","timestamp":timestamp,"time_ms":time_ms}),
    )
}

fn publications(input: &PublicationInput) -> serde_json::Value {
    use serde_json::{Value, json};
    let mut records = BTreeMap::<&str, BTreeMap<&str, Value>>::new();
    let mut young = Vec::new();
    let mut unavailable = false;
    let cutoff = i128::from(input.now_ms) - i128::from(input.hours) * 3_600_000;
    for pkg in &input.packages {
        let publication = publication_record(input.responses.get(&pkg.name), &pkg.version);
        if publication["kind"] == "found" {
            if publication["time_ms"]
                .as_i64()
                .is_some_and(|time| time <= input.now_ms && i128::from(time) > cutoff)
            {
                young.push(pkg);
            }
        } else {
            unavailable = true;
        }
        records
            .entry(&pkg.name)
            .or_default()
            .insert(&pkg.version, publication);
    }
    json!({"publications":records,"young":young,"metadata_unavailable":unavailable})
}

#[derive(Deserialize)]
struct SecurityPlanInput {
    snapshot: Diff,
    young: Vec<Package>,
}

fn security_plan(
    input: &SecurityPlanInput,
) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    use serde_json::json;
    let names: BTreeSet<_> = input.young.iter().map(|pkg| pkg.name.as_str()).collect();
    let inventory =
        |path: &str, content: &str| -> Result<Vec<Package>, Box<dyn std::error::Error>> {
            Ok(
                registry_packages(&BTreeMap::from([(path.into(), content.into())]))?
                    .into_iter()
                    .filter(|pkg| names.contains(pkg.name.as_str()))
                    .collect(),
            )
        };
    let mut workspaces = Vec::new();
    for (path, content) in &input.snapshot.after {
        let old = input.snapshot.before.get(path);
        let before = if let Some(old) = old {
            inventory(path, old)?
        } else {
            Vec::new()
        };
        let after = inventory(path, content)?;
        if (old.is_none() || !before.is_empty()) && !after.is_empty() {
            workspaces.push(SecurityWorkspace {
                new_lock: old.is_none(),
                before,
                after,
            });
        }
    }
    let packages: BTreeSet<_> = workspaces
        .iter()
        .flat_map(|w| w.before.iter())
        .chain(registry_packages(&input.snapshot.after)?.iter())
        .filter(|pkg| names.contains(pkg.name.as_str()))
        .map(|pkg| (pkg.name.clone(), pkg.version.clone()))
        .collect();
    let fresh_names: BTreeSet<_> = input
        .young
        .iter()
        .filter(|pkg| {
            workspaces
                .iter()
                .any(|w| w.new_lock && w.after.contains(pkg))
        })
        .map(|pkg| pkg.name.as_str())
        .collect();
    let mut queries:Vec<_>=packages.iter().map(|(name,version)|json!({"package":{"name":name,"ecosystem":"crates.io"},"version":version})).collect();
    queries.extend(
        fresh_names
            .iter()
            .map(|name| json!({"package":{"name":name,"ecosystem":"crates.io"}})),
    );
    Ok(
        json!({"workspaces":workspaces,"young":input.young,"queries":queries,"packages":packages,"fresh_names":fresh_names}),
    )
}
pub fn transport_plan(operation: &str) -> Result<(), Box<dyn std::error::Error>> {
    let result = match operation {
        "quarantine-publications" => {
            publications(&serde_json::from_reader(std::io::stdin().lock())?)
        }
        "quarantine-security-plan" => {
            security_plan(&serde_json::from_reader(std::io::stdin().lock())?)?
        }
        _ => return Err("Unknown quarantine transport policy".into()),
    };
    serde_json::to_writer(std::io::stdout().lock(), &result)?;
    Ok(())
}

pub fn security() -> Result<(), Box<dyn std::error::Error>> {
    let input: SecurityInput = serde_json::from_reader(std::io::stdin().lock())?;
    serde_json::to_writer(std::io::stdout().lock(), &input.exemptions())?;
    Ok(())
}

pub fn diff() -> Result<(), Box<dyn std::error::Error>> {
    let input: Diff = serde_json::from_reader(std::io::stdin().lock())?;
    serde_json::to_writer(std::io::stdout().lock(), &input.introduced()?)?;
    Ok(())
}

pub fn age() -> Result<(), Box<dyn std::error::Error>> {
    let input: Age = serde_json::from_reader(std::io::stdin().lock())?;
    serde_json::to_writer(std::io::stdout().lock(), &input.issues())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lock(name: &str, version: &str, source: &str) -> String {
        format!("[[package]]\nname = {name:?}\nversion = {version:?}\nsource = {source:?}\n")
    }

    #[test]
    fn exact_publication_rounding_and_malformed_records() -> Result<(), Box<dyn std::error::Error>>
    {
        use serde_json::json;
        let now = crate::calendar::timestamp_ms("2026-12-08T00:00:00Z")?;
        let source = "registry+https://github.com/rust-lang/crates.io-index";
        let input: PublicationInput =
            serde_json::from_value(json!({"now_ms":now,"hours":72,"packages":[
                {"name":"crate","version":"1.0.0","source":source},
                {"name":"crate","version":"1.0.1","source":source},
                {"name":"crate","version":"1.0.2","source":source},
                {"name":"crate","version":"1.0.3","source":source},
                {"name":"crate","version":"1.0.4","source":source}
            ],"responses":{"crate":{"versions":[
                {"num":"1.0.0","created_at":"2026-12-05T00:00:00Z"},
                {"num":"1.0.1","created_at":"2026-12-05T00:00:00.000001Z"},
                {"num":"1.0.3","created_at":"2026-02-31T00:00:00Z"},
                {"num":"1.0.4","created_at":"2020-01-01T00:00:00Z"},
                {"num":"1.0.4","created_at":"2020-01-01T00:00:00Z"}
            ]}}}))?;
        let result = publications(&input);
        assert_eq!(
            result["young"]
                .as_array()
                .ok_or("Missing young versions")?
                .len(),
            1
        );
        assert_eq!(result["young"][0]["version"], "1.0.1");
        assert_eq!(
            result["publications"]["crate"]["1.0.1"]["time_ms"],
            now - 72 * 3_600_000 + 1
        );
        assert_eq!(result["publications"]["crate"]["1.0.2"]["kind"], "missing");
        assert_eq!(result["publications"]["crate"]["1.0.3"]["kind"], "failed");
        assert_eq!(result["publications"]["crate"]["1.0.4"]["kind"], "failed");
        assert_eq!(result["metadata_unavailable"], true);
        Ok(())
    }

    #[test]
    fn registry_union_ignores_moved_crates_and_git_revisions()
    -> Result<(), Box<dyn std::error::Error>> {
        let registry = "registry+https://github.com/rust-lang/crates.io-index";
        let before = BTreeMap::from([("old/Cargo.lock".into(), lock("serde", "1.0.0", registry))]);
        let after = BTreeMap::from([(
            "new/Cargo.lock".into(),
            lock("serde", "1.0.0", registry)
                + &lock("external", "2.0.0", registry)
                + &lock(
                    "own",
                    "1.0.0",
                    "git+https://github.com/codeandsolder/own#revision",
                ),
        )]);
        let introduced = Diff {
            selector: "auto".into(),
            before,
            after,
            removed_manifests: BTreeMap::new(),
        }
        .introduced()?;
        assert_eq!(
            introduced
                .iter()
                .map(|pkg| pkg.name.as_str())
                .collect::<Vec<_>>(),
            ["external"]
        );
        Ok(())
    }

    #[test]
    fn exact_age_boundary_and_failed_metadata() -> Result<(), serde_json::Error> {
        let age: Age = serde_json::from_value(serde_json::json!({
            "now_ms": 259_200_001, "hours": 72,
            "packages": [
                {"name": "old", "version": "1", "source": "registry+index.crates.io"},
                {"name": "young", "version": "1", "source": "registry+index.crates.io"},
                {"name": "missing", "version": "1", "source": "registry+index.crates.io"},
                {"name": "failed", "version": "1", "source": "registry+index.crates.io"}
            ],
            "publications": {
                "old": {"1": {"kind": "found", "time_ms": 1, "timestamp": "old"}},
                "young": {"1": {"kind": "found", "time_ms": 2, "timestamp": "recent"}},
                "failed": {"1": {"kind": "failed", "message": "unreachable"}}
            }
        }))?;
        assert_eq!(
            age.issues(),
            [
                "young 1: published recent, younger than 72h",
                "missing 1: missing authoritative crates.io publication time",
                "failed 1: crates.io lookup failed: unreachable"
            ]
        );
        Ok(())
    }
    #[test]
    fn workspace_consolidation_requires_a_tracked_member_lock()
    -> Result<(), Box<dyn std::error::Error>> {
        let registry = "registry+https://github.com/rust-lang/crates.io-index";
        let before = BTreeMap::from([(
            "package/Cargo.lock".into(),
            lock("serde", "1.0.0", registry),
        )]);
        let after = BTreeMap::from([("Cargo.lock".into(), lock("serde", "1.0.0", registry))]);
        let manifests = |members: Vec<String>, workspace_lock: Option<String>| {
            BTreeMap::from([(
                "package/Cargo.lock".into(),
                RemovedManifest {
                    manifest: "package/Cargo.toml".into(),
                    workspace_lock,
                    members,
                },
            )])
        };
        assert_eq!(
            Diff {
                selector: "auto".into(),
                before: before.clone(),
                after: after.clone(),
                removed_manifests: manifests(
                    vec!["package/Cargo.toml".into()],
                    Some("Cargo.lock".into())
                ),
            }
            .introduced()?,
            Vec::<Package>::new()
        );
        for (members, workspace_lock) in [
            (vec![], Some("Cargo.lock".into())),
            (
                vec!["package/Cargo.toml".into()],
                Some("untracked/Cargo.lock".into()),
            ),
            (
                vec!["unrelated/Cargo.toml".into()],
                Some("Cargo.lock".into()),
            ),
        ] {
            let rejected = Diff {
                selector: "auto".into(),
                before: before.clone(),
                after: after.clone(),
                removed_manifests: manifests(members, workspace_lock),
            }
            .introduced();
            assert!(
                rejected
                    .err()
                    .is_some_and(|error| error.to_string().contains("still exists"))
            );
        }
        let explicit = Diff {
            selector: "package/Cargo.lock".into(),
            before: before.clone(),
            after: BTreeMap::new(),
            removed_manifests: BTreeMap::new(),
        }
        .introduced();
        assert!(
            explicit
                .err()
                .is_some_and(|error| error.to_string().contains("explicitly selected"))
        );
        assert_eq!(
            Diff {
                selector: "auto".into(),
                before,
                after: BTreeMap::new(),
                removed_manifests: BTreeMap::new(),
            }
            .introduced()?,
            Vec::<Package>::new()
        );
        Ok(())
    }

    #[test]
    fn external_registry_versions_remain_quarantined_across_first_party_updates()
    -> Result<(), Box<dyn std::error::Error>> {
        let index = "registry+https://index.crates.io/";
        let git_old = "git+https://github.com/codeandsolder/own#old";
        let git_new = "git+https://github.com/codeandsolder/own#new";
        let prior = lock("serde", "1.0.0", index) + &lock("own", "0.1.0", git_old);
        let current = prior.replace(git_old, git_new)
            + &lock("serde", "1.0.1", index)
            + &lock(
                "other",
                "1.0.0",
                "registry+https://example.invalid/third-party",
            );
        let introduced = Diff {
            selector: "auto".into(),
            before: BTreeMap::from([("a/Cargo.lock".into(), prior)]),
            after: BTreeMap::from([("b/Cargo.lock".into(), current)]),
            removed_manifests: BTreeMap::new(),
        }
        .introduced()?;
        assert_eq!(
            introduced
                .iter()
                .map(|pkg| (pkg.name.as_str(), pkg.version.as_str()))
                .collect::<Vec<_>>(),
            [("serde", "1.0.1")],
        );
        Ok(())
    }
}
