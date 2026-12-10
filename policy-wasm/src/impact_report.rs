//! One interpretation of Nextest terminal outcomes for timing and shadow
//! comparison. Coverage and impact are advisory; native test status is authoritative.
use crate::impact_types::Timing;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fmt::Write,
    io,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
type Identity = (String, String);

fn field<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    Ok(v[key]
        .as_str()
        .filter(|s| !s.is_empty() && !s.contains('\0'))
        .ok_or_else(|| format!("Invalid Nextest field: {key}"))?)
}
fn binary(info: &Value) -> Result<String> {
    let package = field(info, "crate")?;
    let name = field(info, "test_binary")?;
    Ok(match field(info, "kind")? {
        "lib" | "proc-macro" => package.into(),
        "test" => format!("{package}::{name}"),
        kind @ ("bin" | "example" | "bench") => format!("{package}::{kind}/{name}"),
        kind => return Err(format!("Unknown Nextest binary kind {kind}").into()),
    })
}

struct Outcome {
    event: String,
    seconds: Option<f64>,
}
fn filtered(event: &str) -> bool {
    matches!(event, "ignored" | "filtered")
}
fn outcomes(lines: &str) -> Result<BTreeMap<Identity, Outcome>> {
    let mut suites = BTreeMap::new();
    let mut events = Vec::new();
    for line in lines.lines().filter(|line| !line.trim().is_empty()) {
        let item: Value = serde_json::from_str(line)?;
        if item["type"] == "suite" && item["event"] == "started" {
            let info = &item["nextest"];
            let key = format!("{}::{}", field(info, "crate")?, field(info, "test_binary")?);
            let id = binary(info)?;
            if suites.insert(key, id.clone()).is_some_and(|old| old != id) {
                return Err("Ambiguous Nextest binary identity".into());
            }
        } else if item["type"] == "test" && item["name"].is_string() {
            events.push(item);
        }
    }
    let mut result = BTreeMap::<Identity, Outcome>::new();
    for event in events {
        let name = field(&event, "name")?;
        let (suite, test) = name
            .split_once('$')
            .filter(|(s, t)| !s.is_empty() && !t.is_empty())
            .ok_or("Invalid Nextest test name")?;
        let id = suites
            .get(suite)
            .ok_or("Test lacks a matching Nextest suite")?;
        let key = (id.clone(), test.to_owned());
        let kind = field(&event, "event")?;
        if kind == "started"
            || filtered(kind) && result.get(&key).is_some_and(|o| !filtered(&o.event))
        {
            continue;
        }
        let seconds = event["exec_time"]
            .as_f64()
            .filter(|v| v.is_finite() && *v >= 0.0);
        result.insert(
            key,
            Outcome {
                event: kind.into(),
                seconds,
            },
        );
    }
    Ok(result)
}

fn validate_timings(timings: Vec<Timing>) -> Result<Vec<Timing>> {
    let mut seen = BTreeSet::new();
    for timing in &timings {
        if timing.binary_id.is_empty()
            || timing.test_name.is_empty()
            || timing.binary_id.contains('\0')
            || timing.test_name.contains('\0')
            || !timing.seconds.is_finite()
            || timing.seconds < 0.0
            || timing.seconds > 9_007_199_254_740.99
            || !seen.insert((&timing.binary_id, &timing.test_name))
        {
            return Err("Invalid or duplicate test timing identity".into());
        }
    }
    Ok(timings)
}

fn timings(outcomes: &BTreeMap<Identity, Outcome>) -> Result<Vec<Timing>> {
    validate_timings(
        outcomes
            .iter()
            .filter_map(|((id, name), o)| {
                if o.event != "ok" {
                    return None;
                }
                Some(Timing {
                    binary_id: id.clone(),
                    test_name: name.clone(),
                    seconds: o.seconds?,
                })
            })
            .collect(),
    )
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Miss {
    binary_id: String,
    test_name: String,
    event: String,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Assessment {
    evaluable: bool,
    reason: Option<String>,
    cache_status: Option<String>,
    total: usize,
    failed: usize,
    timed_tests: usize,
    execution_seconds: Option<f64>,
    selected: Option<usize>,
    selected_executed: Option<usize>,
    selected_execution_seconds: Option<f64>,
    skipped_execution_seconds: Option<f64>,
    misses: Vec<Miss>,
}
fn assess(
    selection: &Value,
    outcomes: &BTreeMap<Identity, Outcome>,
    full: bool,
) -> Result<Assessment> {
    let executed: Vec<_> = outcomes
        .iter()
        .filter(|(_, o)| !filtered(&o.event))
        .collect();
    let failed = executed.iter().filter(|(_, o)| o.event != "ok").count();
    let timed = executed.iter().filter(|(_, o)| o.seconds.is_some()).count();
    let sum =
        |rows: &[(&Identity, &Outcome)]| rows.iter().filter_map(|(_, o)| o.seconds).sum::<f64>();
    let total_seconds = (timed == executed.len() && !executed.is_empty()).then(|| sum(&executed));
    let cache = selection["cache"]["status"].as_str();
    let mode = selection["selection"]["summary"]["mode"].as_str();
    let selected_tests = selection["selection"]["selected_tests"].as_array();
    let reason = if executed.is_empty() {
        Some("Full Nextest run produced no test outcomes".into())
    } else if !full && failed == 0 {
        Some("Full Nextest failed without an individual failing-test outcome".into())
    } else if !(cache.is_some_and(|v| v.starts_with("hit-"))
        && mode == Some("selection")
        && selected_tests.is_some())
    {
        Some(format!(
            "Selection unavailable or incompatible (cache={}, mode={})",
            cache.unwrap_or("none"),
            mode.unwrap_or("none")
        ))
    } else {
        None
    };
    let mut result = Assessment {
        evaluable: reason.is_none(),
        reason,
        cache_status: cache.map(str::to_owned),
        total: executed.len(),
        failed,
        timed_tests: timed,
        execution_seconds: total_seconds,
        selected: None,
        selected_executed: None,
        selected_execution_seconds: None,
        skipped_execution_seconds: None,
        misses: Vec::new(),
    };
    if result.evaluable {
        let mut selected = BTreeSet::new();
        for entry in selected_tests.ok_or("Missing selected test identities")? {
            selected.insert((
                field(entry, "binary_id")?.to_owned(),
                field(entry, "test_name")?.to_owned(),
            ));
        }
        result.selected = Some(selected.len());
        let mut count = 0;
        let mut selected_seconds = 0.0;
        let mut skipped_seconds = 0.0;
        for (key, outcome) in executed {
            if selected.contains(key) {
                count += 1;
                selected_seconds += outcome.seconds.unwrap_or_default();
            } else {
                skipped_seconds += outcome.seconds.unwrap_or_default();
                if outcome.event != "ok" {
                    result.misses.push(Miss {
                        binary_id: key.0.clone(),
                        test_name: key.1.clone(),
                        event: outcome.event.clone(),
                    });
                }
            }
        }
        result.selected_executed = Some(count);
        if total_seconds.is_some() {
            result.selected_execution_seconds = Some(selected_seconds);
            result.skipped_execution_seconds = Some(skipped_seconds);
        }
    }
    Ok(result)
}

fn summary(a: &Assessment) -> Result<String> {
    let mut out = format!(
        "## Rust test-impact shadow (informational)\n\nThe full Nextest suite remains the authoritative regression gate.\n\nFull Nextest: {} completed tests, {} failures.\n",
        a.total, a.failed
    );
    if let Some(seconds) = a.execution_seconds {
        writeln!(
            out,
            "Observed terminal-attempt test time (summed, not job wall time): {seconds:.2} s."
        )?;
    }
    if let Some(reason) = &a.reason {
        writeln!(out, "Test-impact selection not evaluable: {reason}.")?;
    } else {
        writeln!(
            out,
            "Selected by cargo-affected: {} tests; potential missed regressions: {}.",
            a.selected.unwrap_or_default(),
            a.misses.len()
        )?;
        if let Some(count) = a.selected_executed {
            writeln!(
                out,
                "Among the executed tests, {count}/{} would be selected.",
                a.total
            )?;
        }
        if let (Some(skipped), Some(total)) = (a.skipped_execution_seconds, a.execution_seconds) {
            let saved = if total > 0.0 {
                100.0 * skipped / total
            } else {
                0.0
            };
            writeln!(
                out,
                "Estimated avoidable summed test time: {skipped:.2} s ({saved:.1}%). This is not a measured CI speedup."
            )?;
        }
        for miss in a.misses.iter().take(30) {
            writeln!(
                out,
                "- Potential false negative: `{}::{}` ({}).",
                miss.binary_id.replace('`', "&#96;"),
                miss.test_name.replace('`', "&#96;"),
                miss.event
            )?;
        }
        if a.misses.len() > 30 {
            writeln!(out, "{} additional misses omitted.", a.misses.len() - 30)?;
        }
    }
    Ok(out)
}

#[derive(Deserialize)]
struct Coverage {
    report: Option<Value>,
    status: String,
    directory: String,
    artifact_url: String,
    artifact_subdir: String,
}
fn metric(report: &Value, key: &str) -> Result<Option<(u64, u64)>> {
    let data = report["data"]
        .as_array()
        .filter(|v| !v.is_empty())
        .ok_or("LLVM JSON data is missing")?;
    let mut total = None;
    for entry in data {
        if let Some(value) = entry["totals"].get(key) {
            let covered = value["covered"]
                .as_u64()
                .ok_or("Invalid LLVM coverage totals")?;
            let count = value["count"]
                .as_u64()
                .filter(|c| *c >= covered)
                .ok_or("Invalid LLVM coverage totals")?;
            let (old_covered, old_count): (u64, u64) = total.unwrap_or_default();
            total = Some((
                old_covered
                    .checked_add(covered)
                    .ok_or("Coverage overflow")?,
                old_count.checked_add(count).ok_or("Coverage overflow")?,
            ));
        }
    }
    Ok(total)
}
fn coverage(c: &Coverage) -> Result<String> {
    let mut out = format!(
        "## Rust test coverage (informational)\n\nCoverage is advisory: no percentage threshold and no required quality gate.\n\nWorkspace: `{}`.\n\n",
        c.directory.replace('`', "&#96;")
    );
    if c.status != "success" {
        out.push_str("**Coverage execution did not complete successfully.** See the job logs for details.\n\n");
    }
    let table = (|| -> Result<String> {
        let report = c.report.as_ref().ok_or("LLVM JSON data is missing")?;
        let mut table =
            String::from("| Metric | Covered | Total | Coverage |\n| --- | ---: | ---: | ---: |\n");
        for (label, key) in [
            ("Lines", "lines"),
            ("Functions", "functions"),
            ("Regions", "regions"),
            ("Branches", "branches"),
        ] {
            if let Some((covered, count)) = metric(report, key)? {
                let percent = if count == 0 {
                    "N/A".into()
                } else {
                    let tenth =
                        (u128::from(covered) * 1000 + u128::from(count) / 2) / u128::from(count);
                    format!("{}.{:01}%", tenth / 10, tenth % 10)
                };
                writeln!(table, "| {label} | {covered} | {count} | {percent} |")?;
            }
        }
        Ok(table)
    })();
    match table {
        Ok(table) => out.push_str(&table),
        Err(error) => writeln!(out, "Coverage totals unavailable: {error}")?,
    }
    if !c.artifact_url.is_empty() {
        let path = if c.artifact_subdir.is_empty() {
            "html/index.html".into()
        } else {
            format!("{}/html/index.html", c.artifact_subdir)
        };
        writeln!(
            out,
            "\n[Download the HTML and LCOV report]({}) (open `{path}` inside the artifact).",
            c.artifact_url
        )?;
    }
    Ok(out)
}

#[derive(Deserialize)]
struct Analysis {
    lines: String,
    selection: Option<Value>,
    full: bool,
}
fn analyze(input: &Analysis) -> Result<Value> {
    let outcomes = outcomes(&input.lines)?;
    let timing = timings(&outcomes)?;
    if let Some(selection) = &input.selection {
        let assessment = assess(selection, &outcomes, input.full)?;
        Ok(json!({"timings":timing,"comparison":assessment,"summary":summary(&assessment)?}))
    } else {
        Ok(json!({"timings":timing}))
    }
}
pub fn execute(mode: &str) -> Result<()> {
    let result = match mode {
        "impact-analysis" => analyze(&serde_json::from_reader(io::stdin().lock())?)?,
        "impact-timings" => json!(validate_timings(serde_json::from_reader(
            io::stdin().lock()
        )?)?),
        "impact-coverage-summary" => {
            json!(coverage(&serde_json::from_reader(io::stdin().lock())?)?)
        }
        _ => return Err("Unknown test-impact report operation".into()),
    };
    serde_json::to_writer(io::stdout().lock(), &result)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn lines(rows: &[Value]) -> String {
        rows.iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    }
    #[test]
    fn exact_terminal_identity_and_missed_regressions() -> Result<()> {
        let log = lines(&[
            json!({"type":"suite","event":"started","nextest":{"crate":"app","test_binary":"app","kind":"lib"}}),
            json!({"type":"suite","event":"started","nextest":{"crate":"app","test_binary":"smoke","kind":"test"}}),
            json!({"type":"suite","event":"started","nextest":{"crate":"app","test_binary":"cli","kind":"bin"}}),
            json!({"type":"test","event":"ok","name":"app::app$same","exec_time":4}),
            json!({"type":"test","event":"failed","name":"app::smoke$same","exec_time":12}),
            json!({"type":"test","event":"ok","name":"app::cli$run","exec_time":2}),
            json!({"type":"test","event":"filtered","name":"app::app$same"}),
            json!({"type":"test","event":"ignored","name":"app::cli$ignored"}),
        ]);
        let mut selection = json!({"cache":{"status":"hit-exact"},"selection":{"summary":{"mode":"selection"},"selected_tests":[{"binary_id":"app","test_name":"same"},{"binary_id":"app::bin/cli","test_name":"run"},{"binary_id":"app","test_name":"phantom"}]}});
        let out = outcomes(&log)?;
        let a = assess(&selection, &out, false)?;
        assert!(a.evaluable);
        assert_eq!(
            (a.total, a.failed, a.selected, a.selected_executed),
            (3, 1, Some(3), Some(2))
        );
        assert_eq!(
            (
                a.execution_seconds,
                a.selected_execution_seconds,
                a.skipped_execution_seconds
            ),
            (Some(18.0), Some(6.0), Some(12.0))
        );
        assert_eq!(a.misses[0].binary_id, "app::smoke");
        assert!(summary(&a)?.contains("Potential false negative"));
        assert_eq!(timings(&out)?.len(), 2);
        selection["cache"]["status"] = json!("miss-fingerprint");
        assert!(!assess(&selection, &out, false)?.evaluable);
        assert!(assess(&selection, &out, false)?.misses.is_empty());
        assert!(!assess(&selection, &BTreeMap::new(), true)?.evaluable);
        Ok(())
    }
    #[test]
    fn missing_durations_and_unexplained_failure_are_inconclusive() -> Result<()> {
        let out = outcomes(&lines(&[
            json!({"type":"suite","event":"started","nextest":{"crate":"app","test_binary":"app","kind":"lib"}}),
            json!({"type":"test","event":"ok","name":"app::app$test"}),
        ]))?;
        let selection = json!({"cache":{"status":"hit-exact"},"selection":{"summary":{"mode":"selection"},"selected_tests":[]}});
        let result = assess(&selection, &out, false)?;
        assert!(!result.evaluable && result.execution_seconds.is_none());
        assert!(assess(&selection, &out, true)?.evaluable);
        assert_eq!(timings(&out)?, [] as [Timing; 0]);
        assert!(validate_timings(serde_json::from_value(json!([{"binary_id":"a","test_name":"x","seconds":1},{"binary_id":"a","test_name":"x","seconds":2}]))?).is_err());
        Ok(())
    }
    #[test]
    fn coverage_validation_preserves_advisory_semantics() -> Result<()> {
        let mut c = Coverage {
            report: Some(
                json!({"data":[{"totals":{"lines":{"count":20,"covered":17},"functions":{"count":10,"covered":9},"branches":{"count":0,"covered":0}}}]}),
            ),
            status: "success".into(),
            directory: "smoke".into(),
            artifact_url: "https://github.com/example/report".into(),
            artifact_subdir: "smoke".into(),
        };
        let report = coverage(&c)?;
        assert!(report.contains("Lines | 17 | 20 | 85.0%"));
        assert!(report.contains("Branches | 0 | 0 | N/A"));
        assert!(report.contains("smoke/html/index.html"));
        c.report = Some(json!({"data":[{"totals":{"lines":{"count":4,"covered":5}}}]}));
        assert!(coverage(&c)?.contains("Invalid LLVM coverage totals"));
        c.report = None;
        c.status = "failure".into();
        assert!(coverage(&c)?.contains("did not complete successfully"));
        Ok(())
    }
}
