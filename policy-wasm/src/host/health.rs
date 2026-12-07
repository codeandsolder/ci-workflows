//! Inventory transport for fleet-wide health policy.
use super::{Policy, Result, checked, command};
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};
const ENROLLED: [&str; 10] = [
    "oxc",
    "liberta",
    "cargo-affected",
    "wreq-exp",
    "btls-fast",
    "occt-wasm-truck",
    "hayro",
    "waffle",
    "ngspice",
    "ghidra-firmware-utils",
];
const REPO: &str = "codeandsolder/ci-workflows";
const TITLE: &str = "Upstream tracking fleet health";
fn gh(args: &[&str]) -> Result<String> {
    checked("gh", command("gh", args, None)?)
}
fn api(args: &[&str]) -> Result<Value> {
    Ok(serde_json::from_str(&gh(args)?)?)
}
fn text<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str().ok_or_else(|| format!("Missing {k}").into())
}
fn raw(repo: &str, path: &str, branch: &str) -> Result<Option<String>> {
    let args = [
        "api",
        "-X",
        "GET",
        "-H",
        "Accept: application/vnd.github.raw+json",
        &format!("repos/{repo}/contents/{path}"),
        "-f",
        &format!("ref={branch}"),
    ];
    let output = command("gh", args, None)?;
    if !output.status.success() && String::from_utf8_lossy(&output.stderr).contains("HTTP 404") {
        return Ok(None);
    }
    Ok(Some(checked("gh", output)?))
}
fn inspect(repo: &Value) -> Result<Vec<Value>> {
    let name = text(repo, "full_name")?;
    let known = ENROLLED.contains(&text(repo, "name")?.to_ascii_lowercase().as_str());
    let branch = text(repo, "default_branch")?;
    let pages = api(&[
        "api",
        "--paginate",
        "--slurp",
        &format!("repos/{name}/actions/workflows?per_page=100"),
    ])?;
    let mut found = Vec::new();
    let caller = regex::Regex::new(
        r#"(?m)^\s*uses:\s*['\"]?codeandsolder/ci-workflows/\.github/workflows/upstream-tracking\.yml@"#,
    )?;
    for workflow in pages
        .as_array()
        .ok_or("Missing workflow inventory")?
        .iter()
        .flat_map(|p| p["workflows"].as_array().into_iter().flatten())
    {
        let path = text(workflow, "path")?;
        let lower = path.to_ascii_lowercase();
        if !path.starts_with(".github/workflows/")
            || (!known
                && !["upstream", "sync", "track"]
                    .iter()
                    .any(|needle| lower.contains(needle)))
        {
            continue;
        }
        let Some(source) = raw(name, path, branch)? else {
            continue;
        };
        if !caller.is_match(&source) {
            continue;
        }
        let id = workflow["id"].as_u64().ok_or("Missing workflow ID")?;
        let mut problems = Vec::new();
        let scheduled = match api(&[
            "api",
            "-X",
            "GET",
            &format!("repos/{name}/actions/workflows/{id}/runs"),
            "-f",
            "event=schedule",
            "-f",
            &format!("branch={branch}"),
            "-f",
            "per_page=1",
        ]) {
            Ok(v) => v["workflow_runs"][0].clone(),
            Err(_) => {
                problems.push("Scheduled run API unavailable");
                Value::Null
            }
        };
        let observation = match raw(
            name,
            "observations.json",
            "automation/upstream-observations",
        )
        .and_then(|s| {
            Ok(serde_json::from_str::<Value>(
                &s.ok_or("No observation branch")?,
            )?)
        }) {
            Ok(v) => v,
            Err(_) => {
                problems.push("Observation state API unavailable");
                Value::Null
            }
        };
        let attempt = match (
            observation["attemptRun"]["id"].as_u64(),
            observation["attemptRun"]["attempt"].as_u64(),
        ) {
            (Some(id), Some(n)) if id > 0 && n > 0 => api(&[
                "api",
                &format!("repos/{name}/actions/runs/{id}/attempts/{n}"),
            ])
            .unwrap_or(Value::Null),
            _ => Value::Null,
        };
        let url = if attempt["status"] == "completed" && attempt["conclusion"] != "success" {
            &attempt["html_url"]
        } else {
            &scheduled["html_url"]
        };
        found.push(json!({"repo":name,"path":path,"url":url.as_str().or(workflow["html_url"].as_str()),"problems":problems,"evidence":{"workflow":workflow,"scheduled":scheduled,"observation":observation,"attempt":attempt}}));
    }
    if known && found.is_empty() {
        found.push(
            json!({"repo":name,"problems":["Enrolled repository has no shared tracker caller"]}),
        );
    }
    Ok(found)
}
pub(super) fn run(policy: &Policy, args: &[String]) -> Result<()> {
    let report = args == ["--report"];
    if !args.is_empty() && !report {
        return Err("Expected health [--report]".into());
    }
    let now = u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())?;
    let inventory = api(&[
        "api",
        "--paginate",
        "--slurp",
        "users/codeandsolder/repos?type=owner&per_page=100",
    ])?;
    let repos: Vec<_> = inventory
        .as_array()
        .ok_or("Missing repository inventory")?
        .iter()
        .flat_map(|p| p.as_array().into_iter().flatten())
        .collect();
    let mut rows = Vec::new();
    for name in ENROLLED {
        if !repos.iter().any(|r| {
            r["name"]
                .as_str()
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
        }) {
            rows.push(json!({"repo":format!("codeandsolder/{name}"),"problems":["Enrolled repository missing from public inventory"]}));
        }
    }
    let active: Vec<_> = repos
        .into_iter()
        .filter(|r| r["archived"] == false && r["disabled"] == false && r["name"] != "ci-workflows")
        .collect();
    for batch in active.chunks(4) {
        std::thread::scope(|scope| {
            let jobs: Vec<_> = batch.iter().map(|repo| scope.spawn(move || inspect(repo).unwrap_or_else(|_| vec![json!({"repo":repo["full_name"],"problems":["Cannot verify tracker inventory via API"]})]))).collect();
            for job in jobs {
                rows.extend(job.join().map_err(|_| "Inventory worker panicked")?);
            }
            Ok::<_, Box<dyn std::error::Error>>(())
        })?;
    }
    rows.sort_by(|a, b| {
        a["repo"]
            .as_str()
            .cmp(&b["repo"].as_str())
            .then(a["path"].as_str().cmp(&b["path"].as_str()))
    });
    let result: Value = policy.execute("upstream-health", &json!({"rows":rows,"now":now}))?;
    let markdown = text(&result, "markdown")?;
    let bad = result["bad"].as_u64().ok_or("Missing health count")?;
    println!("{markdown}");
    if report {
        let issues = api(&[
            "issue",
            "list",
            "-R",
            REPO,
            "--state",
            "open",
            "--limit",
            "100",
            "--json",
            "title,number",
        ])?;
        let existing = issues
            .as_array()
            .ok_or("Missing issues")?
            .iter()
            .find(|i| i["title"] == TITLE)
            .and_then(|i| i["number"].as_u64());
        if bad > 0 {
            if let Some(id) = existing {
                gh(&[
                    "issue",
                    "edit",
                    &id.to_string(),
                    "-R",
                    REPO,
                    "--body",
                    markdown,
                ])?;
            } else {
                gh(&[
                    "issue", "create", "--title", TITLE, "-R", REPO, "--body", markdown,
                ])?;
            }
        } else if let Some(id) = existing {
            gh(&[
                "issue",
                "close",
                &id.to_string(),
                "-R",
                REPO,
                "--comment",
                "All enrolled and discovered public trackers are healthy.",
            ])?;
        }
    }
    if bad > 0 {
        return Err(format!("{bad} tracker/inventory records require attention").into());
    }
    Ok(())
}
