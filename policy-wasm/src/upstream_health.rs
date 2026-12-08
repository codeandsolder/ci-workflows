//! Health decisions use observed GitHub facts, not host permissions.
use crate::calendar::timestamp_ms;
use serde_json::{Value, json};
use std::{error::Error, io};

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or("unknown")
}
fn positive(value: &Value) -> bool {
    value.as_u64().is_some_and(|n| n > 0)
}
fn assess(row: &Value, now: i64) -> Vec<String> {
    let (workflow, scheduled, observation, attempt) = (
        &row["workflow"],
        &row["scheduled"],
        &row["observation"],
        &row["attempt"],
    );
    let mut problems = Vec::new();
    if workflow["state"] != "active" {
        problems.push(format!("Workflow {}", text(&workflow["state"])));
    }
    match scheduled["created_at"]
        .as_str()
        .and_then(|s| timestamp_ms(s).ok())
    {
        None => problems.push("No scheduled run".into()),
        Some(created) if now.saturating_sub(created) >= 172_800_000 => {
            problems.push("No scheduled run in 48 hours".into());
        }
        _ => {}
    }
    if scheduled["status"] == "completed" && scheduled["conclusion"] != "success" {
        problems.push(format!("Scheduled run: {}", text(&scheduled["conclusion"])));
    }
    match observation["lastAttempt"].as_i64() {
        Some(last)
            if last >= 0
                && observation["source"].is_string()
                && observation["observations"]
                    .as_array()
                    .is_some_and(|a| !a.is_empty()) =>
        {
            if last > now {
                problems.push("Observation clock in future".into());
            } else if now.saturating_sub(last) >= 172_800_000 {
                problems.push("Observation state stale (48 hours)".into());
            }
        }
        _ => problems.push("Missing or invalid observation state".into()),
    }
    if let Some(run) = observation.get("attemptRun") {
        if !positive(&run["id"])
            || !positive(&run["attempt"])
            || attempt["id"] != run["id"]
            || attempt["run_attempt"] != run["attempt"]
            || attempt["workflow_id"] != workflow["id"]
            || !matches!(
                attempt["event"].as_str(),
                Some("schedule" | "workflow_dispatch")
            )
        {
            problems.push("Cannot verify recorded observation attempt".into());
        } else if attempt["status"] == "completed"
            && attempt["conclusion"] != "success"
            && !(scheduled["id"] == run["id"]
                && scheduled["run_attempt"] == run["attempt"]
                && scheduled["conclusion"] == attempt["conclusion"])
        {
            problems.push(format!(
                "Observation attempt {}/{}: {}",
                run["id"],
                run["attempt"],
                text(&attempt["conclusion"])
            ));
        }
    }
    problems
}

fn report(rows: &[Value], now: i64) -> Value {
    let mut bad = Vec::new();
    for row in rows {
        let mut problems: Vec<String> = row["problems"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s.as_str().map(str::to_owned))
            .collect();
        if let Some(evidence) = row.get("evidence") {
            problems.extend(assess(evidence, now));
        }
        if !problems.is_empty() {
            let repo = text(&row["repo"]);
            let name = row["url"]
                .as_str()
                .map_or_else(|| repo.to_owned(), |url| format!("[{repo}]({url})"));
            bad.push(format!("- {name}: {}", problems.join("; ")));
        }
    }
    json!({"bad":bad.len(),"markdown":format!("Independent daily check of public shared-tracker callers. A failed API lookup is not a healthy result.\n\n{} tracker/inventory records; {} require attention.\n\n{}", rows.len(), bad.len(), bad.join("\n"))})
}

pub fn execute() -> Result<(), Box<dyn Error>> {
    let input: Value = serde_json::from_reader(io::stdin().lock())?;
    let rows = input["rows"]
        .as_array()
        .ok_or("Missing tracker inventory")?;
    let now = input["now"].as_i64().ok_or("Missing clock")?;
    serde_json::to_writer(io::stdout().lock(), &report(rows, now))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn healthy_and_stale_observations_and_failed_exact_attempt() -> Result<(), Box<dyn Error>> {
        let now = timestamp_ms("2026-12-07T12:00:00Z")?;
        let mut row = json!({"workflow":{"state":"active","id":42},"scheduled":{"created_at":"2026-12-06T12:00:00Z","status":"completed","conclusion":"success","id":12346,"run_attempt":1},"observation":{"source":"upstream/repo:main","lastAttempt":now-86_400_000,"observations":[{"sha":"a".repeat(40)}]}});
        assert_eq!(assess(&row, now), Vec::<String>::new());
        row["observation"]["lastAttempt"] = json!(now - 172_800_000);
        assert_eq!(assess(&row, now), ["Observation state stale (48 hours)"]);
        row["observation"]["lastAttempt"] = json!(now - 86_400_000);
        row["observation"]["attemptRun"] = json!({"id":12345,"attempt":1});
        assert_eq!(
            assess(&row, now),
            ["Cannot verify recorded observation attempt"]
        );
        row["attempt"] = json!({"id":12345,"run_attempt":1,"workflow_id":42,"event":"workflow_dispatch","status":"completed","conclusion":"failure"});
        assert_eq!(assess(&row, now), ["Observation attempt 12345/1: failure"]);
        row["attempt"]["conclusion"] = json!("success");
        assert_eq!(assess(&row, now), Vec::<String>::new());
        row["scheduled"]["conclusion"] = json!("cancelled");
        assert_eq!(assess(&row, now), ["Scheduled run: cancelled"]);
        assert_eq!(
            report(
                &[
                    json!({"repo":"owner/ok","problems":[]}),
                    json!({"repo":"owner/missing","problems":["API unavailable"]})
                ],
                now
            )["bad"],
            1
        );
        Ok(())
    }
}
