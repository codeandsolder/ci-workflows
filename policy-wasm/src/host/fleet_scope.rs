//! The shared first-party fleet boundary (not a runner matching rule).
use super::{Result, github};
use serde_json::Value;

pub fn contribution_only(name: &str) -> bool {
    ["codeandsolder/anubis", "codeandsolder/hayro"]
        .iter()
        .any(|repo| name.eq_ignore_ascii_case(repo))
}
pub fn maintained(repo: &Value) -> bool {
    repo["archived"] == false
        && repo["disabled"] != true
        && repo["full_name"].as_str().is_some_and(|name| {
            name.get(.."codeandsolder/".len())
                .is_some_and(|p| p.eq_ignore_ascii_case("codeandsolder/"))
                && !contribution_only(name)
        })
}
pub fn validate(name: &str, first_party: bool) -> Result<()> {
    let valid = |part: &str| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    };
    let (owner, repo) = name.split_once('/').ok_or("Expected OWNER/REPO")?;
    if !valid(owner) || !valid(repo) || first_party && owner != "codeandsolder" {
        return Err("Invalid repository name".into());
    }
    if contribution_only(name) {
        return Err(format!("Contribution-only fork: {name}").into());
    }
    Ok(())
}
pub fn installation() -> Result<Vec<String>> {
    github::pages("installation/repositories", Some("repositories"))?
        .iter()
        .filter(|repo| maintained(repo))
        .map(|repo| Ok(github::string(repo, "full_name")?.to_owned()))
        .collect()
}
