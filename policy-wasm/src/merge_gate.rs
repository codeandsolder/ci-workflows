//! Verify native dependency results without consulting the mutable check API.
use serde_json::Value;
use std::collections::BTreeMap;

fn job_id(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn evaluate(needs: &str, expected: &str) -> Result<(usize, Vec<String>), String> {
    let needs: Value = serde_json::from_str(needs).map_err(|_| "needs must be valid JSON")?;
    let needs = needs.as_object().ok_or("needs must be a JSON object")?;
    let entries: Vec<(String, String)> = serde_json::from_str(expected)
        .map_err(|_| "expected-results must be a JSON array of job/result pairs")?;
    if entries.is_empty() {
        return Err("expected-results must not be empty".into());
    }
    let mut wanted = BTreeMap::new();
    for (name, state) in entries {
        if !job_id(&name) || !matches!(state.as_str(), "success" | "skipped") {
            return Err(
                "expected-results entries must identify a job and success or skipped".into(),
            );
        }
        if wanted.insert(name.clone(), state).is_some() {
            return Err(format!("Duplicate expected job: {name}"));
        }
    }
    if !wanted.values().any(|state| state == "success") {
        return Err("At least one dependency must be required to succeed".into());
    }
    let mut problems = Vec::new();
    for (name, state) in &wanted {
        let Some(value) = needs.get(name) else {
            problems.push(format!("{name}: missing dependency result"));
            continue;
        };
        let observed = value.get("result").and_then(Value::as_str);
        match observed {
            Some(result @ ("success" | "skipped" | "failure" | "cancelled")) => {
                if result != state {
                    problems.push(format!("{name}: expected {state}, got {result}"));
                }
            }
            _ => problems.push(format!("{name}: malformed or unknown result")),
        }
    }
    for name in needs.keys() {
        if !job_id(name) {
            problems.push("Unexpected malformed dependency identifier".into());
        } else if !wanted.contains_key(name) {
            problems.push(format!(
                "{name}: unexpected dependency without an expectation"
            ));
        }
    }
    Ok((wanted.len(), problems))
}

pub fn execute() -> Result<(), String> {
    #[derive(serde::Deserialize)]
    struct Request {
        needs: String,
        expected: String,
    }
    let request: Request = serde_json::from_reader(std::io::stdin().lock())
        .map_err(|_| "Invalid merge gate request")?;
    let (checked, problems) = evaluate(&request.needs, &request.expected)?;
    if problems.is_empty() {
        println!("Merge gate: all {checked} dependency results match the declared expectations.");
        Ok(())
    } else {
        Err(problems.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const REQUIRED: &str = r#"[["scope","success"],["rust","success"]]"#;
    const SKIP: &str = r#"[["scope","success"],["rust","skipped"]]"#;

    #[test]
    fn exact_success_and_skip_contracts() -> Result<(), String> {
        for (result, expected) in [("success", REQUIRED), ("skipped", SKIP)] {
            let needs = json!({"scope":{"result":"success"},"rust":{"result":result}});
            assert_eq!(evaluate(&needs.to_string(), expected)?, (2, Vec::new()));
        }
        for state in ["failure", "cancelled", "skipped"] {
            let needs = json!({"scope":{"result":"success"},"rust":{"result":state}});
            assert_eq!(
                evaluate(&needs.to_string(), REQUIRED)?.1,
                [format!("rust: expected success, got {state}")]
            );
        }
        for state in ["success", "failure", "cancelled"] {
            let needs = json!({"scope":{"result":"success"},"rust":{"result":state}});
            assert_eq!(
                evaluate(&needs.to_string(), SKIP)?.1,
                [format!("rust: expected skipped, got {state}")]
            );
        }
        Ok(())
    }

    #[test]
    fn missing_extra_and_invalid_results_fail_closed() -> Result<(), String> {
        assert_eq!(
            evaluate(r#"{"scope":{"result":"success"}}"#, REQUIRED)?.1,
            ["rust: missing dependency result"]
        );
        assert_eq!(evaluate(r#"{"scope":{"result":"success"},"rust":{"result":"success"},"extra":{"result":"success"}}"#, REQUIRED)?.1, ["extra: unexpected dependency without an expectation"]);
        for value in [
            Value::Null,
            json!([]),
            json!({}),
            json!("success"),
            json!({"result":"neutral"}),
            json!({"result":"SUCCESS"}),
        ] {
            let needs = json!({"scope":{"result":"success"},"rust":value});
            assert_eq!(
                evaluate(&needs.to_string(), REQUIRED)?.1,
                ["rust: malformed or unknown result"]
            );
        }
        Ok(())
    }

    #[test]
    fn malformed_or_vacuous_expectations_are_rejected_without_leaking_outputs() {
        for expected in [
            "null",
            "{}",
            "[]",
            r#"[["scope","skipped"]]"#,
            r#"[["scope","failure"]]"#,
            r#"[["scope","success"],["scope","success"]]"#,
            r#"[["scope","success"],["bad id","skipped"]]"#,
            r#"[["scope","success","extra"]]"#,
            "[null]",
            r#"[[12,"success"]]"#,
        ] {
            assert!(
                evaluate(
                    r#"{"scope":{"result":"success","outputs":{"secret":"not for logs"}}}"#,
                    expected
                )
                .is_err()
            );
        }
        for needs in ["null", "[]", "12", "\"success\""] {
            assert!(evaluate(needs, REQUIRED).is_err());
        }
        assert_eq!(
            evaluate("{secret", REQUIRED).err().as_deref(),
            Some("needs must be valid JSON")
        );
    }

    #[test]
    fn identifiers_are_literal_and_outputs_are_not_diagnostics() -> Result<(), String> {
        assert_eq!(
            evaluate("{}", r#"[["constructor","success"]]"#)?.1,
            ["constructor: missing dependency result"]
        );
        assert_eq!(
            evaluate(
                r#"{"__proto__":{"result":"success"}}"#,
                r#"[["__proto__","success"]]"#
            )?,
            (1, Vec::new())
        );
        let (_, errors) = evaluate(
            r#"{"scope":{"result":"cancelled","outputs":{"secret":"not for logs"}}}"#,
            r#"[["scope","success"]]"#,
        )?;
        assert_eq!(errors, ["scope: expected success, got cancelled"]);
        Ok(())
    }
}
