//! Native transport for the shared portable quarantine decision.
use super::{Policy, Result, quarantine_http, quarantine_snapshot};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
struct SecurityPlan {
    workspaces: Vec<Value>,
    young: Vec<Value>,
    queries: Vec<Value>,
    packages: Vec<(String, String)>,
    fresh_names: Vec<String>,
}
fn query(url: &str, body: Option<&Value>) -> Result<Value> {
    let response = quarantine_http::request(url, body, 30_000)?;
    if !(200..300).contains(&response.status) {
        return Err(format!("OSV HTTP {}", response.status).into());
    }
    Ok(response.body)
}

fn query_ids(plan: &SecurityPlan) -> Result<Vec<BTreeSet<String>>> {
    let mut pending: Vec<_> = plan.queries.iter().cloned().enumerate().collect();
    let mut ids = vec![BTreeSet::new(); pending.len()];
    let mut seen = vec![BTreeSet::new(); pending.len()];
    for _ in 0..20 {
        if pending.is_empty() {
            return Ok(ids);
        }
        let mut next = Vec::new();
        for chunk in pending.chunks(100) {
            let response = query(
                "https://api.osv.dev/v1/querybatch",
                Some(&json!({"queries":chunk.iter().map(|(_,q)|q).collect::<Vec<_>>()})),
            )?;
            let results = response["results"]
                .as_array()
                .filter(|v| v.len() == chunk.len())
                .ok_or("Incomplete OSV batch")?;
            for ((index, request), result) in chunk.iter().zip(results) {
                if !result.is_object() {
                    return Err("Invalid OSV result".into());
                }
                if let Some(vulns) = result.get("vulns") {
                    for vuln in vulns.as_array().ok_or("Invalid OSV vulnerabilities")? {
                        let id = vuln["id"]
                            .as_str()
                            .filter(|v| {
                                !v.is_empty()
                                    && v.bytes().all(|b| {
                                        b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')
                                    })
                            })
                            .ok_or("Invalid OSV advisory ID")?;
                        ids[*index].insert(id.into());
                    }
                }
                if let Some(token) = result.get("next_page_token") {
                    let token = token.as_str().ok_or("Invalid OSV page token")?;
                    if !token.is_empty() {
                        if !seen[*index].insert(token.to_owned()) {
                            return Err("Repeated OSV page token".into());
                        }
                        let mut request = request.clone();
                        request["page_token"] = json!(token);
                        next.push((*index, request));
                    }
                }
            }
        }
        pending = next;
    }
    if pending.is_empty() {
        Ok(ids)
    } else {
        Err("OSV pagination limit exceeded".into())
    }
}
fn exemptions(policy: &Policy, snapshot: &Value, young: &Value) -> Result<Vec<Value>> {
    let plan: SecurityPlan = policy.execute(
        "quarantine-security-plan",
        &json!({"snapshot":snapshot,"young":young}),
    )?;
    if plan.workspaces.is_empty() {
        return Ok(Vec::new());
    }
    let ids = query_ids(&plan)?;
    let mut matches = BTreeMap::<String, BTreeMap<String, &BTreeSet<String>>>::new();
    for ((name, version), set) in plan.packages.iter().zip(&ids) {
        matches
            .entry(name.clone())
            .or_default()
            .insert(version.clone(), set);
    }
    let package_matches: BTreeMap<_, _> = plan
        .fresh_names
        .iter()
        .zip(ids.iter().skip(plan.packages.len()))
        .collect();
    let distinct: BTreeSet<_> = ids.iter().flatten().collect();
    let mut advisories = BTreeMap::new();
    for id in distinct {
        let advisory = query(&format!("https://api.osv.dev/v1/vulns/{id}"), None)?;
        if advisory["id"] != *id || !advisory["affected"].is_array() {
            return Err("Invalid OSV advisory".into());
        }
        advisories.insert(id, advisory);
    }
    policy.execute("quarantine-security",&json!({"workspaces":plan.workspaces,"young":plan.young,"matches":matches,"package_matches":package_matches,"advisories":advisories}))
}

pub fn run(policy: &Policy, args: &[String]) -> Result<u8> {
    let [reference, hours, selector] = args else {
        return Err("usage: ci-host quarantine BASE_REF HOURS LOCKFILE".into());
    };
    let hours: u64 = hours.parse()?;
    let snapshot = serde_json::to_value(quarantine_snapshot::gather(
        &policy.root,
        reference,
        selector,
    )?)?;
    let mut packages: Vec<Value> = policy.execute("quarantine-diff", &snapshot)?;
    let count = packages.len();
    if count != 0 {
        let now = super::runner_io::now_ms()?;
        let responses = quarantine_http::publications(&packages)?;
        let result: Value = policy.execute(
            "quarantine-publications",
            &json!({"packages":packages,"now_ms":now,"hours":hours,"responses":responses}),
        )?;
        let young = &result["young"];
        if young.as_array().is_some_and(|v| !v.is_empty()) {
            match exemptions(policy, &snapshot, young) {
                Ok(exemptions) => {
                    for exemption in &exemptions {
                        eprintln!(
                            "OSV security override: {} {} fixes {}",
                            exemption["package"]["name"],
                            exemption["package"]["version"],
                            exemption["advisories"]
                        );
                    }
                    packages.retain(|pkg| {
                        !exemptions
                            .iter()
                            .any(|exemption| exemption["package"] == *pkg)
                    });
                }
                Err(error) => eprintln!(
                    "OSV security exemption unavailable; normal quarantine remains active: {error}"
                ),
            }
        }
        let issues:Vec<String>=policy.execute("quarantine-age",&json!({"now_ms":now,"hours":hours,"packages":packages,"publications":result["publications"]}))?;
        if !issues.is_empty() {
            let unavailable = result["metadata_unavailable"]
                .as_bool()
                .ok_or("Missing publication availability")?;
            eprintln!(
                "{}",
                if unavailable {
                    "Cargo release-age quarantine cannot verify authoritative publication metadata:"
                } else {
                    "Cargo release-age quarantine is still active:"
                }
            );
            for issue in issues {
                eprintln!("- {issue}");
            }
            return Ok(if unavailable { 11 } else { 10 });
        }
    }
    println!(
        "Cargo release-age quarantine passed for {count} newly introduced crates.io package versions across {}.",
        if selector == "auto" {
            "all tracked Cargo.lock files"
        } else {
            selector
        }
    );
    Ok(0)
}
