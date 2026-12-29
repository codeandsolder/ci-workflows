//! Evidence-backed terminal CI gate enrollment policy. No GitHub mutations
//! occur here; the native host supplies exact proof and active rules.
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeSet, error::Error, io};
type Result<T> = std::result::Result<T, Box<dyn Error>>;
const NAME: &str = "Native Renovate CI";
const SUFFIX: &str = " / Verify expected job results";

fn verified(contexts: &[String], checks: &[Value], sha: &str) -> Result<Vec<Value>> {
    if contexts.is_empty()
        || contexts.iter().collect::<BTreeSet<_>>().len() != contexts.len()
        || contexts.iter().any(|c| !c.ends_with(SUFFIX))
    {
        return Err("Supply every reviewed, uniquely named terminal merge-gate context".into());
    }
    contexts
        .iter()
        .map(|context| {
            let mut matches = checks.iter().filter(|check| check["name"] == *context);
            let check = matches
                .next()
                .ok_or_else(|| format!("Missing gate: {context}"))?;
            if matches.next().is_some() {
                return Err(format!("Ambiguous gate: {context}").into());
            }
            let id = check["app"]["id"]
                .as_u64()
                .filter(|id| *id > 0)
                .ok_or("Missing Actions integration")?;
            if check["head_sha"] != sha
                || check["app"]["slug"] != "github-actions"
                || check["status"] != "completed"
                || check["conclusion"] != "success"
            {
                return Err(format!(
                    "Gate has no successful current GitHub Actions result: {context}"
                )
                .into());
            }
            Ok(json!({"context":context,"integration_id":id}))
        })
        .collect()
}
fn desired(branch: &str, checks: &[Value]) -> Value {
    json!({"name":NAME,"target":"branch","enforcement":"active","bypass_actors":[],"conditions":{"ref_name":{"include":[format!("refs/heads/{branch}")],"exclude":[]}},"rules":[{"type":"required_status_checks","parameters":{"required_status_checks":checks,"strict_required_status_checks_policy":true,"do_not_enforce_on_create":false}}]})
}
fn parameters_match(rule: &Value, checks: &[Value]) -> bool {
    rule["type"] == "required_status_checks"
        && rule["parameters"]["strict_required_status_checks_policy"] == true
        && rule["parameters"]["do_not_enforce_on_create"] != true
        && rule["parameters"]["required_status_checks"]
            .as_array()
            .is_some_and(|actual| {
                actual.len() == checks.len()
                    && checks.iter().all(|check| {
                        actual.iter().any(|v| {
                            v["context"] == check["context"]
                                && v["integration_id"] == check["integration_id"]
                        })
                    })
            })
}
fn checks_of(desired: &Value) -> Result<&[Value]> {
    desired["rules"][0]["parameters"]["required_status_checks"]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| "Missing desired checks".into())
}
fn existing_matches(existing: &Value, desired: &Value) -> Result<bool> {
    Ok(existing["name"] == NAME
        && existing["target"] == "branch"
        && existing["enforcement"] == "active"
        && existing["bypass_actors"] == json!([])
        && existing["conditions"]["ref_name"] == desired["conditions"]["ref_name"]
        && existing["rules"]
            .as_array()
            .is_some_and(|rules| rules.len() == 1)
        && parameters_match(&existing["rules"][0], checks_of(desired)?))
}
fn active_matches(active: &[Value], desired: &Value, id: u64) -> Result<bool> {
    let checks = checks_of(desired)?;
    Ok(active
        .iter()
        .any(|rule| rule["ruleset_id"] == id && parameters_match(rule, checks)))
}
#[derive(Deserialize)]
struct Plan {
    branch: String,
    repository: String,
    current: String,
    proof: Value,
    contexts: Vec<String>,
    pr_checks: Vec<Value>,
    main_checks: Vec<Value>,
}
fn plan(input: &Plan) -> Result<Value> {
    let proof = &input.proof;
    let pr = proof["head"]["sha"]
        .as_str()
        .ok_or("Missing proof commit")?;
    if proof["merged"] != true
        || proof["base"]["ref"] != input.branch
        || proof["base"]["repo"]["full_name"] != input.repository
        || !crate::workflow::full_sha(pr)
        || !crate::workflow::full_sha(&input.current)
    {
        return Err("Proof must be a merged PR into the current default branch".into());
    }
    let previous = verified(&input.contexts, &input.pr_checks, pr)?;
    let current = verified(&input.contexts, &input.main_checks, &input.current)?;
    if previous != current {
        return Err("Gate integration changed".into());
    }
    Ok(desired(&input.branch, &current))
}
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    Plan {
        evidence: Plan,
    },
    Existing {
        existing: Value,
        desired: Value,
    },
    Active {
        rules: Vec<Value>,
        desired: Value,
        id: u64,
    },
}
pub fn execute() -> Result<()> {
    let request = serde_json::from_reader(io::stdin().lock())?;
    let result = match request {
        Request::Plan { evidence } => plan(&evidence)?,
        Request::Existing { existing, desired } => json!(existing_matches(&existing, &desired)?),
        Request::Active { rules, desired, id } => json!(active_matches(&rules, &desired, id)?),
    };
    serde_json::to_writer(io::stdout().lock(), &result)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_current_attributed_unique_terminal_checks() -> Result<()> {
        let sha = "a".repeat(40);
        let context = format!("CI{SUFFIX}");
        let good = json!({"name":context,"head_sha":sha,"app":{"slug":"github-actions","id":15368},"status":"completed","conclusion":"success"});
        let contexts = vec![context.clone()];
        let checks = verified(&contexts, std::slice::from_ref(&good), &sha)?;
        assert_eq!(checks, [json!({"context":context,"integration_id":15368})]);
        for bad in [
            vec![],
            vec![good.clone(), good.clone()],
            vec![
                json!({"name":context,"head_sha":sha,"app":{"slug":"other","id":15368},"status":"completed","conclusion":"success"}),
            ],
            vec![
                json!({"name":context,"head_sha":sha,"app":{"slug":"github-actions","id":15368},"status":"completed","conclusion":"skipped"}),
            ],
        ] {
            assert!(verified(&contexts, &bad, &sha).is_err());
        }
        assert!(verified(&contexts, std::slice::from_ref(&good), &"b".repeat(40)).is_err());
        assert!(verified(&[context.clone(), context], &[good], &sha).is_err());
        let target = desired("main", &checks);
        let mut existing = target.clone();
        existing["id"] = json!(10);
        assert!(existing_matches(&existing, &target)?);
        existing["bypass_actors"] = json!([{"actor_id":1}]);
        assert!(!existing_matches(&existing, &target)?);
        let mut active = target["rules"][0].clone();
        active["ruleset_id"] = json!(10);
        assert!(active_matches(&[active.clone()], &target, 10)?);
        assert!(!active_matches(&[active.clone()], &target, 11)?);
        active["parameters"]["required_status_checks"][0]["integration_id"] = json!(1);
        assert!(!active_matches(&[active], &target, 10)?);
        Ok(())
    }
}
