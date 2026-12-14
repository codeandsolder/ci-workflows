//! Portable dependency scanner report interpretation and mandatory gate.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{error::Error, fmt::Write, io, path::Path};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

#[derive(Default, Deserialize)]
struct Scan {
    stdout: String,
    stderr: String,
    status: Option<i32>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct Input {
    audit: Option<Scan>,
    unused: Option<Scan>,
    anoint: Option<Scan>,
}

#[derive(Serialize)]
struct Diagnostic {
    severity: String,
    code: String,
    message: String,
}

#[derive(Serialize)]
struct Audit {
    diagnostics: Vec<Diagnostic>,
    errors: Vec<String>,
    findings: Vec<Diagnostic>,
    failed: bool,
}

fn text<'a>(value: &'a Value, key: &str, fallback: &'a str) -> &'a str {
    value[key].as_str().unwrap_or(fallback)
}

fn audit(scan: Option<&Scan>) -> Audit {
    let mut result = Audit {
        diagnostics: Vec::new(),
        errors: Vec::new(),
        findings: Vec::new(),
        failed: true,
    };
    let Some(scan) = scan else { return result };
    for line in scan
        .stdout
        .lines()
        .chain(scan.stderr.lines())
        .filter(|line| !line.trim().is_empty())
    {
        match serde_json::from_str::<Value>(line) {
            Ok(record) => {
                let fields = &record["fields"];
                match record["type"].as_str() {
                    Some("diagnostic") => {
                        let severity = text(fields, "severity", "unknown");
                        let code = text(fields, "code", "?");
                        let message = text(fields, "message", "");
                        if matches!(severity, "warning" | "error") {
                            result.findings.push(Diagnostic {
                                severity: severity.into(),
                                code: code.into(),
                                message: message.into(),
                            });
                        }
                        result.diagnostics.push(Diagnostic {
                            severity: severity.into(),
                            code: code.into(),
                            message: message.into(),
                        });
                    }
                    Some("log") if fields["level"] == "ERROR" => result
                        .errors
                        .push(text(fields, "message", "Unspecified cargo-deny error").into()),
                    _ => (),
                }
            }
            Err(_) => result.errors.push(format!(
                "Unparseable cargo-deny output: {}",
                line.chars().take(180).collect::<String>()
            )),
        }
    }
    if let Some(error) = &scan.error {
        result.errors.push(error.clone());
    }
    // A genuine advisory can explain exit 1, but a broken transport cannot.
    result.failed = !result.errors.is_empty()
        || match scan.status {
            Some(0) => false,
            Some(1) => !result.findings.iter().any(|d| d.severity == "error"),
            _ => true,
        };
    result
}

#[derive(Serialize)]
struct UnusedFinding {
    package: String,
    dependency: String,
    manifest: String,
}

#[derive(Serialize)]
struct Unused {
    findings: Vec<UnusedFinding>,
    failed: bool,
}

fn parse_unused(raw: &str) -> Result<Vec<UnusedFinding>> {
    let result: Value = serde_json::from_str(raw)?;
    let object = result.as_object().ok_or("Invalid cargo-machete report")?;
    let Some(crates) = object.get("crates") else {
        return Ok(Vec::new());
    };
    let mut findings = Vec::new();
    for entry in crates.as_array().ok_or("Invalid crates array")? {
        let package = entry["package_name"]
            .as_str()
            .ok_or("Missing package name")?;
        let manifest = entry["manifest_path"]
            .as_str()
            .ok_or("Missing manifest path")?;
        for dependency in entry["unused"].as_array().ok_or("Invalid unused array")? {
            findings.push(UnusedFinding {
                package: package.into(),
                manifest: manifest.into(),
                dependency: dependency.as_str().ok_or("Invalid dependency name")?.into(),
            });
        }
    }
    Ok(findings)
}

fn unused(scan: Option<&Scan>) -> Unused {
    if let Some(scan) = scan
        && scan.error.is_none()
        && matches!(scan.status, Some(0 | 1))
        && let Ok(findings) = parse_unused(&scan.stdout)
        && ((scan.status == Some(1)) != findings.is_empty())
    {
        return Unused {
            findings,
            failed: false,
        };
    }
    Unused {
        findings: Vec::new(),
        failed: true,
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Anoint {
    findings: Vec<Value>,
    packages: usize,
    version: Option<String>,
    policy_triggered: bool,
    failed: bool,
}

fn suggestion(value: &Value, package: Option<&Value>) -> Result<Value> {
    let mut result = value
        .as_object()
        .ok_or("Invalid dependency suggestion")?
        .clone();
    if !matches!(
        value["kind"].as_str(),
        Some(
            "ModernAlternative"
                | "FeatureOptimization"
                | "StdReplacement"
                | "ComboWin"
                | "CapabilityOverlap"
                | "AdvisoryOverlap"
                | "Unmaintained"
        )
    ) || !matches!(value["impact"].as_str(), Some("High" | "Medium" | "Low"))
        || ["current", "recommended", "reason"]
            .iter()
            .any(|key| !value[*key].is_string())
    {
        return Err("Invalid dependency suggestion".into());
    }
    let metadata = if let Some(package) = package {
        json!({"scope":"package","package":package["name"],"packageVersion":package["version"],"manifest":package["manifest_path"]})
    } else {
        let grouped = matches!(
            value["kind"].as_str(),
            Some("ModernAlternative" | "FeatureOptimization" | "StdReplacement" | "Unmaintained")
        ) && value["consumers"].as_array().is_some_and(|names| {
            let unique: std::collections::BTreeSet<_> = names
                .iter()
                .filter_map(Value::as_str)
                .filter(|name| !name.is_empty())
                .collect();
            unique.len() == names.len() && unique.len() >= 2
        });
        if (value["kind"] != "AdvisoryOverlap" && !grouped) || !value["package"].is_null() {
            return Err("Invalid workspace suggestion scope".into());
        }
        json!({"scope":"workspace","package":null,"packageVersion":null,"manifest":null})
    };
    result.extend(
        metadata
            .as_object()
            .ok_or("Invalid scope metadata")?
            .clone(),
    );
    Ok(Value::Object(result))
}

fn parse_anoint(scan: &Scan, policy_triggered: bool) -> Result<Anoint> {
    let report: Value = serde_json::from_str(&scan.stdout)?;
    let version = report["cargo_anoint_version"]
        .as_str()
        .ok_or("Missing scanner version")?;
    let packages = report["packages"]
        .as_array()
        .filter(|v| !v.is_empty())
        .ok_or("Invalid workspace report")?;
    if report["workspace_scan"] != true {
        return Err("Expected workspace report".into());
    }
    let mut findings = Vec::new();
    for package in packages {
        if ["name", "version", "manifest_path"]
            .iter()
            .any(|key| !package[*key].is_string())
        {
            return Err("Invalid package report".into());
        }
        for entry in package["dependency_suggestions"]
            .as_array()
            .ok_or("Missing package suggestions")?
        {
            findings.push(suggestion(entry, Some(package))?);
        }
    }
    if let Some(entries) = report.get("workspace_suggestions") {
        for entry in entries.as_array().ok_or("Invalid workspace suggestions")? {
            findings.push(suggestion(entry, None)?);
        }
    }
    if policy_triggered && findings.is_empty() {
        return Err("Policy exit without findings".into());
    }
    Ok(Anoint {
        findings,
        packages: packages.len(),
        version: Some(version.into()),
        policy_triggered,
        failed: false,
    })
}

fn anoint(scan: Option<&Scan>) -> Anoint {
    if let Some(scan) = scan {
        let policy_triggered = scan.status == Some(1)
            && matches!(
                scan.stderr.trim_end().lines().last(),
                Some(
                    "Error: exiting with non-zero status: potential overlapping dependency providers"
                        | "Error: exiting with non-zero status: at least one dependency suggestion matched --fail-on"
                )
            );
        if scan.error.is_none()
            && (scan.status == Some(0) || policy_triggered)
            && let Ok(report) = parse_anoint(scan, policy_triggered)
        {
            return report;
        }
    }
    Anoint {
        findings: Vec::new(),
        packages: 0,
        version: None,
        policy_triggered: false,
        failed: true,
    }
}

fn gate(report: &Anoint) -> Option<String> {
    if report.failed {
        return Some("cargo-anoint unavailable or invalid report".into());
    }
    let overlaps: Vec<_> = report
        .findings
        .iter()
        .filter(|v| v["kind"] == "CapabilityOverlap")
        .map(|v| format!("{}: {}", text(v, "package", "?"), text(v, "current", "?")))
        .collect();
    if !overlaps.is_empty() {
        return Some(format!(
            "Unresolved dependency provider overlaps: {}",
            overlaps.join("; ")
        ));
    }
    report
        .policy_triggered
        .then(|| "Repository cargo-anoint failure policy triggered".into())
}

fn escaped(value: &str) -> String {
    let mut result = String::new();
    for c in value.chars() {
        match c {
            '&' => result.push_str("&amp;"),
            '<' => result.push_str("&lt;"),
            '>' => result.push_str("&gt;"),
            '\r' | '\n' => result.push(' '),
            '\\' | '`' | '*' | '_' | '{' | '}' | '[' | ']' | '(' | ')' | '#' | '+' | '-' | '.'
            | '!' | '|' => {
                result.push('\\');
                result.push(c);
            }
            _ => result.push(c),
        }
    }
    result
}

const fn status(
    failed: bool,
    count: usize,
    nonempty: &'static str,
    empty: &'static str,
) -> &'static str {
    if failed {
        "Unavailable"
    } else if count > 0 {
        nonempty
    } else {
        empty
    }
}

fn anoint_summary(out: &mut String, anoint: &Anoint) -> Result<()> {
    if !anoint.failed {
        let overlaps = anoint
            .findings
            .iter()
            .filter(|v| v["kind"] == "CapabilityOverlap")
            .count();
        let advisory = anoint
            .findings
            .iter()
            .filter(|v| v["kind"] == "AdvisoryOverlap")
            .count();
        writeln!(
            out,
            "Cargo-anoint {}: {} workspace member(s); {overlaps} potential capability overlaps, {advisory} advisory overlaps, {} other dependency recommendations.\n",
            escaped(anoint.version.as_deref().unwrap_or("?")),
            anoint.packages,
            anoint.findings.len() - overlaps - advisory
        )?;
        out.push_str("The scan includes all features and dependency roles across the Cargo platform union. Unexempted focused overlaps fail CI; workload-sensitive findings remain advisory. Review feature/target exclusivity and build/dev roles before consolidating.\n\n");
        if anoint.policy_triggered {
            out.push_str("The repository's own anoint.toml failure policy triggered. The mandatory scanner gate failed.\n\n");
        }
        let mut findings: Vec<_> = anoint.findings.iter().collect();
        findings.sort_by_key(|v| match v["kind"].as_str() {
            Some("CapabilityOverlap") => 0,
            Some("AdvisoryOverlap") => 1,
            _ => match v["impact"].as_str() {
                Some("High") => 2,
                Some("Medium") => 3,
                _ => 4,
            },
        });
        for v in findings.iter().take(40) {
            let owner = if v["scope"] == "workspace" {
                "Workspace"
            } else {
                text(v, "package", "?")
            };
            writeln!(
                out,
                "- **{}** [{}, {}]: {} → {}. {}",
                escaped(owner),
                text(v, "kind", "?"),
                text(v, "impact", "?"),
                escaped(text(v, "current", "")),
                escaped(text(v, "recommended", "")),
                escaped(text(v, "reason", ""))
            )?;
            if let Some(consumers) = v["consumers"].as_array()
                && consumers.len() > 1
            {
                let names: Vec<_> = consumers
                    .iter()
                    .filter_map(Value::as_str)
                    .map(escaped)
                    .collect();
                writeln!(out, "  - Consumers: {}", names.join(", "))?;
            }
            if let Some(owners) = v["owners"].as_array() {
                for edge in owners.iter().take(12) {
                    writeln!(
                        out,
                        "  - Declared by {} → {} ({}, {})",
                        escaped(text(edge, "owner", "?")),
                        escaped(text(edge, "dependency", "?")),
                        escaped(text(edge, "role", "?")),
                        escaped(text(edge, "target", "all targets"))
                    )?;
                    if let Some(features) = edge["feature_forwarding"].as_array()
                        && !features.is_empty()
                    {
                        let names: Vec<_> = features
                            .iter()
                            .filter_map(Value::as_str)
                            .map(escaped)
                            .collect();
                        writeln!(out, "    - Feature forwarding: {}", names.join(", "))?;
                    }
                }
                if owners.len() > 12 {
                    writeln!(
                        out,
                        "  - …and {} more declaring edges in the structured diagnostics",
                        owners.len() - 12
                    )?;
                }
            }
        }
        if findings.len() > 40 {
            writeln!(
                out,
                "- …and {} more in the structured diagnostics",
                findings.len() - 40
            )?;
        }
        out.push('\n');
    }
    Ok(())
}

fn summary(audit: &Audit, unused: &Unused, anoint: &Anoint) -> Result<String> {
    let mut out = String::from(
        "## Rust dependency health\n\nNo additional compilation. Cargo-anoint is required; RustSec and unused-dependency reports remain advisory.\n\n| Check | Findings | Status |\n| --- | ---: | --- |\n",
    );
    writeln!(
        out,
        "| RustSec / cargo-deny | {} | {} |",
        audit.findings.len(),
        status(
            audit.failed,
            audit.findings.len(),
            "Review advisories",
            "No findings"
        )
    )?;
    writeln!(
        out,
        "| Unused direct dependencies / cargo-machete | {} | {} |",
        unused.findings.len(),
        status(
            unused.failed,
            unused.findings.len(),
            "Review candidates",
            "No candidates"
        )
    )?;
    let anoint_status = if anoint.failed {
        "Unavailable (gate failed)"
    } else if gate(anoint).is_some() {
        "Gate failed"
    } else {
        status(
            false,
            anoint.findings.len(),
            "Review candidates",
            "No candidates",
        )
    };
    writeln!(
        out,
        "| Dependency consolidation / cargo-anoint | {} | {anoint_status} |\n",
        anoint.findings.len()
    )?;
    if !audit.findings.is_empty() {
        out.push_str("**Advisories and warnings**\n\n");
        for finding in audit.findings.iter().take(30) {
            writeln!(
                out,
                "- {} ({}): {}",
                escaped(&finding.code),
                escaped(&finding.severity),
                escaped(&finding.message)
            )?;
        }
        if audit.findings.len() > 30 {
            writeln!(
                out,
                "- …and {} more in the artifact",
                audit.findings.len() - 30
            )?;
        }
        out.push('\n');
    }
    if !unused.findings.is_empty() {
        out.push_str("**Potentially unused dependencies** (heuristic; inspect build scripts, generated code, feature combinations, and FFI before removal)\n\n");
        for finding in unused.findings.iter().take(40) {
            writeln!(
                out,
                "- {}: {}",
                escaped(&finding.package),
                escaped(&finding.dependency)
            )?;
        }
        if unused.findings.len() > 40 {
            writeln!(
                out,
                "- …and {} more in the artifact",
                unused.findings.len() - 40
            )?;
        }
        out.push('\n');
    }
    anoint_summary(&mut out, anoint)?;
    if audit.failed || unused.failed || anoint.failed {
        out.push_str("One or more scanners did not complete. Inspect the raw diagnostics (public artifact or private job log); an unavailable scan is not a clean audit.\n\n");
    }
    out.push_str("Advisory reporting is not a vulnerability acceptance or release-age policy. The existing 72-hour crates.io gate remains independent.\n\n");
    Ok(out)
}

fn report(input: &Input) -> Result<Value> {
    let audit = audit(input.audit.as_ref());
    let unused = unused(input.unused.as_ref());
    let anoint = anoint(input.anoint.as_ref());
    Ok(
        json!({"summary":summary(&audit,&unused,&anoint)?,"failure":gate(&anoint),"audit":audit,"unused":unused,"anoint":anoint}),
    )
}

fn directories(root: &Path, values: Vec<String>) -> Result<Vec<String>> {
    if values.is_empty() {
        return Err("working-directories must be a nonempty JSON array".into());
    }
    let mut result = Vec::new();
    for value in values {
        let dir = crate::workspace::relative_directory(root, &value)?;
        if !result.contains(&dir) {
            result.push(dir);
        }
    }
    Ok(result)
}

pub fn execute(root: &Path, operation: &str) -> Result<()> {
    let result = match operation {
        "dependency-directories" => json!(directories(
            root,
            serde_json::from_reader(io::stdin().lock())?
        )?),
        "dependency-report" => report(&serde_json::from_reader(io::stdin().lock())?)?,
        _ => return Err("Unknown dependency policy".into()),
    };
    serde_json::to_writer(io::stdout().lock(), &result)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn scan(raw: &Value, status: i32, stderr: &str) -> Scan {
        Scan {
            stdout: raw.to_string(),
            stderr: stderr.into(),
            status: Some(status),
            error: None,
        }
    }
    fn suggestion(kind: &str) -> Value {
        json!({"kind":kind,"current":"wreq+reqwest","recommended":"wreq","reason":"<img src=x>\n![image](url)","impact":"Medium"})
    }
    fn workspace(suggestions: &[Value]) -> Value {
        json!({"cargo_anoint_version":"fixture","workspace_scan":true,"packages":[{"name":"app","version":"0.1.0","manifest_path":"Cargo.toml","dependency_suggestions":suggestions}]})
    }
    #[test]
    fn mandatory_scanner_reports_and_policy_exits() -> Result<()> {
        for (kind, blocked) in [
            ("ModernAlternative", false),
            ("CapabilityOverlap", true),
            ("AdvisoryOverlap", false),
        ] {
            let result = anoint(Some(&scan(&workspace(&[suggestion(kind)]), 0, "")));
            assert!(!result.failed);
            assert_eq!(gate(&result).is_some(), blocked);
            assert_eq!(result.findings[0]["package"], "app");
        }
        let result = anoint(Some(&scan(
            &workspace(&[suggestion("ModernAlternative")]),
            1,
            "Error: exiting with non-zero status: at least one dependency suggestion matched --fail-on\n",
        )));
        assert!(result.policy_triggered && !result.failed);
        assert!(gate(&result).is_some());
        for raw in [
            json!({}),
            workspace(&[Value::Null]),
            workspace(&[suggestion("Unknown")]),
        ] {
            assert!(anoint(Some(&scan(&raw, 0, ""))).failed);
        }
        assert!(anoint(Some(&scan(&workspace(&[]), 1, "metadata failed"))).failed);
        let mut raw = workspace(&[suggestion("ModernAlternative")]);
        raw["workspace_suggestions"] = json!([suggestion("AdvisoryOverlap")]);
        let result = report(&Input {
            audit: None,
            unused: None,
            anoint: Some(scan(&raw, 0, "")),
        })?;
        let summary = result["summary"].as_str().ok_or("Missing summary")?;
        assert!(summary.contains("**Workspace** [AdvisoryOverlap"));
        assert!(!summary.contains("<img") && !summary.contains("![image]"));
        Ok(())
    }
    #[test]
    fn grouped_recommendations_keep_owners_and_do_not_weaken_overlap_gate() -> Result<()> {
        let mut raw = workspace(&[]);
        raw["packages"].as_array_mut().ok_or("packages")?.push(json!({
            "name":"other","version":"0.1.0","manifest_path":"other/Cargo.toml","dependency_suggestions":[]
        }));
        let mut grouped = suggestion("Unmaintained");
        grouped["consumers"] = json!(["app", "other"]);
        grouped["owners"] = json!([{"owner":"helper@1.0.0","dependency":"paste@1.0.0","role":"normal","target":null,"feature_forwarding":["paste/tokens"]}]);
        raw["workspace_suggestions"] = json!([grouped]);
        let result = report(&Input {
            audit: None,
            unused: None,
            anoint: Some(scan(&raw, 0, "")),
        })?;
        let summary = result["summary"].as_str().ok_or("Missing summary")?;
        assert!(summary.contains("Consumers: app, other"));
        assert!(summary.contains("Declared by helper@1\\.0\\.0"));
        assert!(summary.contains("Feature forwarding: paste/tokens"));
        let accepted = anoint(Some(&scan(&raw, 0, "")));
        assert!(!accepted.failed && gate(&accepted).is_none());
        raw["workspace_suggestions"][0]["kind"] = json!("CapabilityOverlap");
        assert!(anoint(Some(&scan(&raw, 0, ""))).failed);
        raw["workspace_suggestions"][0]["kind"] = json!("Unmaintained");
        raw["workspace_suggestions"][0]["consumers"] = json!(["app", "app"]);
        assert!(anoint(Some(&scan(&raw, 0, ""))).failed);
        Ok(())
    }
    #[test]
    fn advisory_scanner_status_is_not_a_clean_audit() {
        let warning = json!({"type":"diagnostic","fields":{"severity":"warning","code":"yanked","message":"yanked"}});
        assert_eq!(audit(Some(&scan(&warning, 0, ""))).findings.len(), 1);
        assert!(
            audit(Some(&scan(
                &json!({"type":"log","fields":{"level":"ERROR","message":"unavailable"}}),
                1,
                ""
            )))
            .failed
        );
        let raw = json!({"crates":[{"package_name":"app","manifest_path":"Cargo.toml","unused":["local_helper"]}]});
        let result = unused(Some(&scan(&raw, 1, "")));
        assert!(!result.failed);
        assert_eq!(result.findings[0].dependency, "local_helper");
        assert!(unused(Some(&scan(&raw, 0, ""))).failed);
        assert!(unused(Some(&scan(&json!({}), 1, ""))).failed);
        assert!(!unused(Some(&scan(&json!({}), 0, ""))).failed);
    }
}
