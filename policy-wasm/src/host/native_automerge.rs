//! Explicit enrollment of a reviewed CI gate, only after the actual
//! immutable default-branch and merged-PR evidence is accepted by WASI.
use super::{Policy, Result, fleet_scope, github};
use serde_json::{Value, json};

fn existing(policy: &Policy, actual: &Value, desired: &Value) -> Result<()> {
    let matches: bool = policy.execute(
        "native-automerge",
        &json!({"op":"existing","existing":actual,"desired":desired}),
    )?;
    if matches {
        Ok(())
    } else {
        Err("Existing ruleset differs; reconcile explicitly".into())
    }
}
pub fn run(policy: &Policy, args: &[String]) -> Result<()> {
    let [mode, repo, number, contexts @ ..] = args else {
        return Err(
            "usage: ci-host native-automerge plan|apply OWNER/REPO MERGED_PR CONTEXT...".into(),
        );
    };
    if !matches!(mode.as_str(), "plan" | "apply") {
        return Err("Expected plan or apply".into());
    }
    fleet_scope::validate(repo, true)?;
    let number: u64 = number.parse()?;
    if number == 0 || contexts.is_empty() {
        return Err("Expected a merged PR and reviewed gate contexts".into());
    }
    let root = format!("repos/{repo}");
    let metadata = github::get(&root)?;
    if !fleet_scope::maintained(&metadata) {
        return Err("Repository is outside active fleet scope".into());
    }
    let branch = github::string(&metadata, "default_branch")?;
    let repository = github::string(&metadata, "full_name")?;
    let encoded = github::encode(branch);
    let active_rules = format!("{root}/rules/branches/{encoded}");
    github::get(&active_rules)?;
    let proof = github::get(&format!("{root}/pulls/{number}"))?;
    let ref_endpoint = format!("{root}/git/ref/heads/{encoded}");
    let reference = github::get(&ref_endpoint)?;
    let current = github::string(&reference["object"], "sha")?;
    let pr = github::string(&proof["head"], "sha")?;
    let checks = |sha: &str| {
        github::pages(
            &format!("{root}/commits/{sha}/check-runs?filter=latest"),
            Some("check_runs"),
        )
    };
    let desired:Value=policy.execute("native-automerge",&json!({"op":"plan","evidence":{"branch":branch,"repository":repository,"current":current,"proof":proof,"contexts":contexts,"pr_checks":checks(pr)?,"main_checks":checks(current)?}}))?;
    let list = github::pages(&format!("{root}/rulesets?includes_parents=false"), None)?;
    let mut matching = list.iter().filter(|r| r["name"] == desired["name"]);
    let mut id = matching.next().map(|r| github::id(r, "id")).transpose()?;
    if matching.next().is_some() {
        return Err("Ambiguous native automerge ruleset".into());
    }
    if let Some(id) = id {
        existing(
            policy,
            &github::get(&format!("{root}/rulesets/{id}"))?,
            &desired,
        )?;
    }
    if mode == "plan" {
        println!(
            "{}",
            serde_json::to_string_pretty(
                &json!({"repo":repo,"branch":branch,"current":current,"desired":desired,"existing":id,"apply":false})
            )?
        );
        return Ok(());
    }
    if github::get(&ref_endpoint)?["object"]["sha"] != current {
        return Err("Default branch advanced; retry".into());
    }
    if id.is_none() {
        id = Some(github::id(
            &github::mutate(&format!("{root}/rulesets"), "POST", Some(&desired))?,
            "id",
        )?);
    }
    let id = id.ok_or("Missing native automerge ruleset")?;
    existing(
        policy,
        &github::get(&format!("{root}/rulesets/{id}"))?,
        &desired,
    )?;
    let active: bool = policy.execute(
        "native-automerge",
        &json!({"op":"active","rules":github::get(&active_rules)?,"desired":desired,"id":id}),
    )?;
    if !active {
        return Err("Required CI rules not confirmed active; native auto-merge unchanged".into());
    }
    if github::get(&ref_endpoint)?["object"]["sha"] != current {
        return Err("Default branch advanced; retry".into());
    }
    if metadata["allow_auto_merge"] != true {
        github::mutate(&root, "PATCH", Some(&json!({"allow_auto_merge":true})))?;
    }
    if github::get(&root)?["allow_auto_merge"] != true {
        return Err("GitHub auto-merge not enabled".into());
    }
    println!(
        "{}",
        serde_json::to_string_pretty(
            &json!({"repo":repo,"branch":branch,"current":current,"ruleset":id,"contexts":contexts,"allow_auto_merge":true,"next":"Extend github>codeandsolder/ci-workflows:renovate-native-automerge after the existing shared preset"})
        )?
    );
    Ok(())
}
