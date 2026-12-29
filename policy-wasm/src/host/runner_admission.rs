//! GitHub-resolved job selectors, never reconstructed from Actions YAML.
use super::{Policy, Result, fleet_scope, github, runner_io};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

fn classify(
    policy: &Policy,
    requests: &[Value],
    runners: &[Value],
    mode: &str,
) -> Result<Vec<Value>> {
    let decisions: Vec<Value> = policy.execute(
        "runner-admission",
        &json!({"mode":mode,"requests":requests,"runners":runners}),
    )?;
    if decisions.len() != requests.len() {
        return Err("Invalid runner decision cardinality".into());
    }
    Ok(decisions)
}
fn audit(policy: &Policy, repo: &str) -> Result<Value> {
    let endpoint = format!("repos/{repo}/actions");
    let mut runs = BTreeMap::new();
    for status in ["queued", "in_progress", "waiting", "requested", "pending"] {
        for run in github::pages(
            &format!("{endpoint}/runs?status={status}"),
            Some("workflow_runs"),
        )? {
            runs.insert(github::id(&run, "id")?, run);
        }
    }
    let runs: Vec<_> = runs.into_values().collect();
    let jobs = github::map(&runs, 6, |run| {
        github::id(run, "id")
            .and_then(|id| {
                github::pages(
                    &format!("{endpoint}/runs/{id}/jobs?filter=latest"),
                    Some("jobs"),
                )
            })
            .map_err(|e| e.to_string())
    })?;
    let mut waiting = Vec::new();
    let mut no_jobs = Vec::new();
    for (run, jobs) in runs.iter().zip(jobs) {
        let jobs = jobs?;
        if jobs.is_empty() {
            no_jobs.push(run["id"].clone());
        }
        for job in jobs {
            if matches!(
                job["status"].as_str(),
                Some("queued" | "waiting" | "pending" | "requested")
            ) {
                waiting.push(json!({"run":run["id"],"branch":run["head_branch"],"job":job["id"],"name":job["name"],"createdAt":job["created_at"],"labels":job["labels"],"status":job["status"]}));
            }
        }
    }
    let requests: Vec<_> = waiting
        .iter()
        .map(|job| {
            if job["labels"].is_null() {
                json!([])
            } else {
                job["labels"].clone()
            }
        })
        .collect();
    let preliminary = classify(policy, &requests, &[], "audit")?;
    let decisions = if preliminary.iter().any(|d| d["status"] == "unregistered") {
        classify(
            policy,
            &requests,
            &github::pages(&format!("{endpoint}/runners"), Some("runners"))?,
            "audit",
        )?
    } else {
        preliminary
    };
    for (job, decision) in waiting.iter_mut().zip(decisions) {
        job["availability"] = decision;
    }
    Ok(json!({"repo":repo,"workflowRuns":runs.len(),"noJobs":no_jobs,"waiting":waiting}))
}
pub fn run(policy: &Policy, args: &[String]) -> Result<u8> {
    match args {
        [op, repo, labels @ ..] if op == "require" => {
            fleet_scope::validate(repo, true)?;
            let decisions = classify(
                policy,
                &[json!(labels)],
                &github::pages(&format!("repos/{repo}/actions/runners"), Some("runners"))?,
                "require",
            )?;
            let mut decision = decisions
                .into_iter()
                .next()
                .ok_or("Missing runner decision")?;
            decision["repo"] = json!(repo);
            decision["labels"] = json!(labels);
            println!("{decision}");
            Ok(u8::from(!matches!(
                decision["status"].as_str(),
                Some("available" | "busy")
            )))
        }
        [op, repos @ ..] if op == "audit" => {
            let repos = if repos.is_empty() {
                fleet_scope::installation()?
            } else {
                for repo in repos {
                    fleet_scope::validate(repo, true)?;
                }
                repos.to_vec()
            };
            let unique: BTreeSet<_> = repos.iter().collect();
            let repos: Vec<_> = unique.into_iter().collect();
            let results = github::map(&repos, 6, |repo| {
                audit(policy, repo).unwrap_or_else(|e| json!({"repo":repo,"error":e.to_string()}))
            })?;
            let mut outcomes = BTreeMap::<String, usize>::new();
            for job in results
                .iter()
                .flat_map(|r| r["waiting"].as_array().into_iter().flatten())
            {
                *outcomes
                    .entry(github::string(&job["availability"], "status")?.to_owned())
                    .or_default() += 1;
            }
            let failed = results.iter().any(|r| !r["error"].is_null())
                || ["unregistered", "offline"]
                    .iter()
                    .any(|status| outcomes.contains_key(*status));
            println!(
                "{}",
                serde_json::to_string_pretty(
                    &json!({"at":runner_io::iso_time(runner_io::now_ms()?)?,"outcomes":outcomes,"results":results})
                )?
            );
            Ok(u8::from(failed))
        }
        _ => {
            eprintln!(
                "usage: ci-host runner-availability require OWNER/REPO LABEL... | audit [OWNER/REPO...]"
            );
            Ok(64)
        }
    }
}
