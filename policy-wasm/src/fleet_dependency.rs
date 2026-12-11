//! Fleet report selection and aggregation, preserving exact source identity
//! and distinguishing unavailable evidence from a clean scanner result.
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, error::Error, io};
type Result<T> = std::result::Result<T, Box<dyn Error>>;
const PREFIX: &str = "rust-dependency-health-";

fn candidate(run: &Value) -> Result<bool> {
    let name = run["name"].as_str().unwrap_or_default();
    let include = regex::Regex::new(
        r"(?i)(?:^CI$|Rust|Dependency consolidation|Dependency gate|Solver CI|Repository checks|Build Salad)",
    )?;
    let exclude = regex::Regex::new(
        r"(?i)(?:duplicate|source quality|quarantine|release-age|publish|license review)",
    )?;
    Ok(run["status"] == "completed" && include.is_match(name) && !exclude.is_match(name))
}
fn artifact(a: &Value) -> bool {
    a["expired"] == false
        && a["name"].as_str().is_some_and(|n| n.starts_with(PREFIX))
        && a["workflow_run"]["id"].is_u64()
}
fn groups(runs: &[Value], artifacts: &[Value], branch: Option<&str>) -> Result<Vec<Vec<Value>>> {
    let mut by_run = BTreeMap::new();
    for run in runs {
        if candidate(run)? {
            by_run.insert(run["id"].as_u64().ok_or("Missing run ID")?, run.clone());
        }
    }
    for a in artifacts.iter().filter(|a| artifact(a)) {
        let mut run = a["workflow_run"].clone();
        let id = run["id"].as_u64().ok_or("Missing artifact run ID")?;
        if let std::collections::btree_map::Entry::Vacant(entry) = by_run.entry(id) {
            run["created_at"] = a["created_at"].clone();
            run["status"] = json!("completed");
            entry.insert(run);
        }
    }
    let mut ordered = Vec::new();
    for run in by_run.into_values() {
        let Some(name) = run["head_branch"].as_str() else {
            continue;
        };
        if branch.is_some_and(|branch| branch != name)
            || run["head_sha"].as_str().is_none_or(str::is_empty)
        {
            continue;
        }
        let timestamp = crate::calendar::timestamp_ms(
            run["created_at"].as_str().ok_or("Missing run timestamp")?,
        )?;
        ordered.push((timestamp, run));
    }
    ordered.sort_by_key(|a| std::cmp::Reverse(a.0));
    let mut keys = BTreeMap::new();
    let mut result: Vec<Vec<Value>> = Vec::new();
    for (_, run) in ordered {
        let key = (
            run["head_branch"]
                .as_str()
                .ok_or("Missing branch")?
                .to_owned(),
            run["head_sha"]
                .as_str()
                .ok_or("Missing revision")?
                .to_owned(),
        );
        let index = *keys.entry(key).or_insert_with(|| {
            result.push(Vec::new());
            result.len() - 1
        });
        result[index].push(run);
    }
    result.truncate(5);
    Ok(result)
}
// Accumulate each delimited JSON object in linear time. Braces inside
// quoted strings and escapes cannot terminate the outer report.
#[derive(Default)]
struct JsonRecord {
    buffer: String,
    depth: usize,
    in_string: bool,
    escaped: bool,
}
enum RecordStatus {
    Pending,
    Complete,
    Invalid,
}
impl JsonRecord {
    fn line(&mut self, content: &str) -> RecordStatus {
        if self.buffer.is_empty() && !content.starts_with('{') {
            return RecordStatus::Invalid;
        }
        if !self.buffer.is_empty() {
            self.buffer.push('\n');
        }
        if self.buffer.len().saturating_add(content.len()) > 32 * 1024 * 1024 {
            return RecordStatus::Invalid;
        }
        self.buffer.push_str(content);
        for byte in content.bytes() {
            if self.in_string {
                if self.escaped {
                    self.escaped = false;
                } else if byte == b'\\' {
                    self.escaped = true;
                } else if byte == b'"' {
                    self.in_string = false;
                }
            } else {
                match byte {
                    b'"' => self.in_string = true,
                    b'{' | b'[' => self.depth += 1,
                    b'}' | b']' => {
                        let Some(depth) = self.depth.checked_sub(1) else {
                            return RecordStatus::Invalid;
                        };
                        self.depth = depth;
                    }
                    _ => (),
                }
            }
        }
        if self.depth == 0 && !self.in_string {
            RecordStatus::Complete
        } else {
            RecordStatus::Pending
        }
    }
}
fn log_reports(log: &str) -> Result<Vec<Value>> {
    let prefix = regex::Regex::new(r"^([^\t]+)\t([^\t]+)\t\d{4}-\d\d-\d\dT\S+ (.*)$")?;
    let path = regex::Regex::new(r"^(?:/|[A-Za-z]:[\\/]).*[\\/]results\.json$")?;
    let mut pending = BTreeMap::<(String, String), JsonRecord>::new();
    let mut reports = Vec::new();
    for line in log.lines() {
        let Some(captures) = prefix.captures(line) else {
            continue;
        };
        let key = (captures[1].to_owned(), captures[2].to_owned());
        let content = &captures[3];
        if path.is_match(content) {
            pending.insert(key, JsonRecord::default());
            continue;
        }
        let Some(record) = pending.get_mut(&key) else {
            continue;
        };
        match record.line(content) {
            RecordStatus::Pending => (),
            RecordStatus::Invalid => {
                pending.remove(&key);
            }
            RecordStatus::Complete => {
                if let Ok(value) = serde_json::from_str::<Value>(&record.buffer)
                    && value.is_object()
                {
                    reports.push(value);
                }
                pending.remove(&key);
            }
        }
    }
    Ok(reports)
}
fn normalize(report: &Value, source: &Value) -> Option<Value> {
    let directory = report["directory"].as_str().filter(|dir| !dir.is_empty())?;
    let scan = report["anoint"].as_object()?;
    let valid = scan.get("failed") == Some(&Value::Bool(false))
        && scan
            .get("packages")
            .and_then(Value::as_u64)
            .is_some_and(|count| count > 0)
        && scan.get("version").and_then(Value::as_str).is_some()
        && scan
            .get("findings")
            .and_then(Value::as_array)
            .is_some_and(|findings| {
                findings.iter().all(|finding| {
                    ["kind", "current", "recommended", "impact"]
                        .iter()
                        .all(|key| finding[*key].is_string())
                })
            });
    let val = |key: &str| {
        if valid {
            report["anoint"][key].clone()
        } else {
            Value::Null
        }
    };
    let error = if valid {
        None
    } else {
        Some(
            report["anointError"]
                .as_str()
                .or_else(|| report["anointStderr"].as_str())
                .filter(|v| !v.is_empty())
                .unwrap_or("Unavailable or invalid scanner report"),
        )
    };
    Some(
        json!({"directory":directory,"source":source,"available":valid,"packages":val("packages"),"version":val("version"),"findings":val("findings"),"error":error,"policyTriggered":if valid{json!(report["anoint"]["policyTriggered"]==true)}else{Value::Null}}),
    )
}
fn priority(value: &Value) -> u8 {
    match value["impact"].as_str() {
        Some("High") => 3,
        Some("Medium") => 2,
        Some("Low") => 1,
        _ => 0,
    }
}
fn summarize(reports: &[Value]) -> Result<Value> {
    let mut workspaces = BTreeMap::<String, &Value>::new();
    for report in reports.iter().filter(|r| !r.is_null()) {
        let directory = report["directory"]
            .as_str()
            .ok_or("Missing workspace directory")?;
        let entry = workspaces.entry(directory.to_owned()).or_insert(report);
        if (*entry)["available"] != true && report["available"] == true {
            *entry = report;
        }
    }
    let mut packages = 0_u64;
    let mut raw = 0_usize;
    let mut usable = 0;
    let mut distinct = BTreeMap::<(String, String, String), &Value>::new();
    for report in workspaces.values().filter(|r| r["available"] == true) {
        usable += 1;
        packages = packages
            .checked_add(report["packages"].as_u64().ok_or("Invalid package count")?)
            .ok_or("Package count overflow")?;
        for finding in report["findings"].as_array().ok_or("Missing findings")? {
            raw += 1;
            let field = |key: &str| -> Result<String> {
                Ok(finding[key].as_str().ok_or("Invalid finding")?.to_owned())
            };
            let entry = distinct
                .entry((field("kind")?, field("current")?, field("recommended")?))
                .or_insert(finding);
            if priority(finding) > priority(entry) {
                *entry = finding;
            }
        }
    }
    let high = distinct.values().filter(|f| f["impact"] == "High").count();
    let overlap = |kind: &str| {
        distinct
            .values()
            .filter(|f| f["kind"] == kind)
            .copied()
            .collect::<Vec<_>>()
    };
    let n = usable > 0;
    Ok(
        json!({"reports":workspaces.values().collect::<Vec<_>>(),"packages":n.then_some(packages),"raw":n.then_some(raw),"unique":n.then_some(distinct.len()),"high":n.then_some(high),"overlaps":n.then(||overlap("CapabilityOverlap")),"advisoryOverlaps":n.then(||overlap("AdvisoryOverlap")),"allRetrievedReportsAvailable":n&&usable==workspaces.len()}),
    )
}
fn report_jobs(jobs: &[Value]) -> Result<Vec<u64>> {
    let step = regex::Regex::new(
        r"(?i)(?:Enforce dependency consolidation|Report dependency advisories|Collect mandatory dependency scan)",
    )?;
    jobs.iter()
        .filter(|job| {
            job["steps"].as_array().is_some_and(|steps| {
                steps.iter().any(|s| {
                    s["conclusion"] != "skipped"
                        && s["name"].as_str().is_some_and(|name| step.is_match(name))
                })
            })
        })
        .map(|job| {
            job["databaseId"]
                .as_u64()
                .ok_or_else(|| "Missing report job ID".into())
        })
        .collect()
}
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    Groups {
        runs: Vec<Value>,
        artifacts: Vec<Value>,
        branch: Option<String>,
    },
    Artifacts {
        artifacts: Vec<Value>,
    },
    Logs {
        log: String,
        source: Value,
    },
    Reports {
        reports: Vec<Value>,
        source: Value,
    },
    Summary {
        reports: Vec<Value>,
    },
    Jobs {
        jobs: Vec<Value>,
    },
}
fn evaluate(request: &Request) -> Result<Value> {
    Ok(match request {
        Request::Groups {
            runs,
            artifacts,
            branch,
        } => json!(groups(runs, artifacts, branch.as_deref())?),
        Request::Artifacts { artifacts } => {
            json!(artifacts.iter().filter(|a| artifact(a)).collect::<Vec<_>>())
        }
        Request::Logs { log, source } => json!(
            log_reports(log)?
                .iter()
                .filter_map(|r| normalize(r, source))
                .collect::<Vec<_>>()
        ),
        Request::Reports { reports, source } => json!(
            reports
                .iter()
                .filter_map(|r| normalize(r, source))
                .collect::<Vec<_>>()
        ),
        Request::Summary { reports } => summarize(reports)?,
        Request::Jobs { jobs } => json!(report_jobs(jobs)?),
    })
}
pub fn execute() -> Result<()> {
    let request = serde_json::from_reader(io::stdin().lock())?;
    serde_json::to_writer(io::stdout().lock(), &evaluate(&request)?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn report(directory: &str, impact: &str) -> Value {
        json!({"directory":directory,"anoint":{"failed":false,"packages":2,"version":"0.4.1","policyTriggered":false,"findings":[{"kind":"ModernAlternative","current":"old","recommended":"new","impact":impact}]}})
    }
    #[test]
    fn exact_report_boundaries_and_compact_native_output() -> Result<()> {
        let good = report(".", "High");
        let empty = json!({"directory":"fuzz","anoint":{"failed":false,"packages":2,"version":"0.4.1","findings":[]}});
        let prefix = "strict / rust\tUNKNOWN STEP\t2026-11-28T07:01:00Z ";
        let log = format!(
            "{prefix}/tmp/results.json\n{prefix}{good}\n{prefix}/tmp/fuzz/results.json\n{}",
            serde_json::to_string_pretty(&empty)?.lines().fold(
                String::new(),
                |mut output, line| {
                    output.push_str(prefix);
                    output.push_str(line);
                    output.push('\n');
                    output
                }
            )
        );
        let values = log_reports(&log)?;
        assert_eq!(values.len(), 2);
        let source = json!({"type":"log","runId":1});
        let normalized: Vec<_> = values
            .iter()
            .filter_map(|r| normalize(r, &source))
            .collect();
        let result = summarize(&normalized)?;
        assert_eq!(result["packages"], 4);
        assert_eq!(result["raw"], 1);
        assert_eq!(result["unique"], 1);
        assert_eq!(result["allRetrievedReportsAvailable"], true);
        assert_eq!(
            log_reports(&format!(
                "{prefix}/tmp/results.json\n{prefix}{{\n{prefix}unrelated"
            ))?,
            [] as [Value; 0]
        );
        assert!(normalize(&json!({"directory":".","audit":{}}), &source).is_none());
        let invalid = normalize(
            &json!({"directory":".","anoint":{"failed":true,"packages":0,"findings":[]}}),
            &source,
        )
        .ok_or("Missing invalid report")?;
        let result = summarize(&[invalid])?;
        assert!(result["raw"].is_null());
        assert_eq!(result["allRetrievedReportsAvailable"], false);
        Ok(())
    }
    #[test]
    fn workspace_dedup_and_highest_impact() -> Result<()> {
        let source = json!({});
        let first = normalize(&report(".", "High"), &source).ok_or("Missing report")?;
        let mut second = report("fuzz", "Low");
        second["anoint"]["findings"].as_array_mut().ok_or("Missing findings")?.push(json!({"kind":"AdvisoryOverlap","current":"a+b","recommended":"one","impact":"Medium"}));
        let second = normalize(&second, &source).ok_or("Missing second report")?;
        let result = summarize(&[first.clone(), first, second])?;
        assert_eq!(result["packages"], 4);
        assert_eq!(result["raw"], 3);
        assert_eq!(result["unique"], 2);
        assert_eq!(result["high"], 1);
        assert_eq!(
            result["advisoryOverlaps"]
                .as_array()
                .ok_or("Missing overlaps")?
                .len(),
            1
        );
        Ok(())
    }
    #[test]
    fn exact_revision_groups() -> Result<()> {
        let run = |id, branch, sha, time, name| json!({"id":id,"head_branch":branch,"head_sha":sha,"created_at":time,"name":name,"status":"completed"});
        let runs = [
            run(1, "main", "a", "2026-11-28T01:00:00Z", "CI"),
            run(2, "main", "b", "2026-11-28T02:00:00Z", "CI"),
            run(3, "pr", "c", "2026-11-28T03:00:00Z", "CI"),
            run(4, "main", "b", "2026-11-28T02:01:00Z", "Strict Rust"),
            run(
                5,
                "main",
                "d",
                "2026-11-28T04:00:00Z",
                "Duplicate-code regression",
            ),
        ];
        let result = groups(&runs, &[], Some("main"))?;
        assert_eq!(
            result
                .iter()
                .map(|g| g.iter().map(|r| r["id"].clone()).collect::<Vec<_>>())
                .collect::<Vec<_>>(),
            [vec![json!(4), json!(2)], vec![json!(1)]]
        );
        Ok(())
    }
}
