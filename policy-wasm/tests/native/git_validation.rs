use super::*;
use crate::test_fixture::Fixture;
use serde_json::json;

fn checked_git(root: &Path, args: &[&str]) -> Result<String> {
    git_text(root, args).ok_or_else(|| format!("git {args:?} failed").into())
}

fn commit(root: &Path, message: &str) -> Result<String> {
    checked_git(root, &["add", "-A"])?;
    checked_git(root, &["commit", "-qm", message])?;
    Ok(checked_git(root, &["rev-parse", "HEAD"])?.trim().to_owned())
}

fn repository() -> Result<(Fixture, String)> {
    let fixture = Fixture::create()?;
    let root = fixture.root();
    checked_git(root, &["init", "-qb", "main"])?;
    checked_git(root, &["config", "user.name", "CI fixture"])?;
    checked_git(root, &["config", "user.email", "fixture@example.invalid"])?;
    checked_git(root, &["config", "commit.gpgsign", "false"])?;
    fixture.write("src/nested/code.rs", "old\n")?;
    fixture.write("README.md", "old\n")?;
    let base = commit(root, "initial")?;
    Ok((fixture, base))
}

fn scopes() -> BTreeMap<String, Vec<String>> {
    BTreeMap::from([
        (
            "source".to_owned(),
            vec!["src/**".to_owned(), "**/*.java".to_owned()],
        ),
        ("docs".to_owned(), vec!["README.md".to_owned()]),
    ])
}

#[test]
fn independent_scope_selection_uses_exact_trees_and_fails_closed() -> Result<()> {
    let (fixture, base) = repository()?;
    let root = fixture.root();
    fixture.write("README.md", "doc update\n")?;
    let docs = commit(root, "docs")?;
    assert_eq!(
        select_all(root, "push", &json!({"before":base}), &scopes())?,
        BTreeMap::from([("docs".into(), true), ("source".into(), false)])
    );
    fixture.write("nested/Code.java", "class Code {}")?;
    let java = commit(root, "nested java")?;
    assert!(select_all(root, "push", &json!({"before":docs}), &scopes())?["source"]);
    checked_git(root, &["mv", "src/nested/code.rs", "retired.rs"])?;
    let moved = commit(root, "move")?;
    assert!(select_all(root, "push", &json!({"before":java}), &scopes())?["source"]);
    assert!(
        select_all(root, "push", &json!({"before":moved}), &scopes())?
            .values()
            .all(|selected| !selected)
    );
    for event in [
        "pull_request",
        "merge_group",
        "workflow_dispatch",
        "unknown",
        "push",
    ] {
        assert!(
            select_all(root, event, &json!({}), &scopes())?
                .values()
                .all(|selected| *selected)
        );
    }
    fixture.write("policy-wasm/src/merge_gate.rs", "changed")?;
    commit(root, "change gate")?;
    assert!(
        select_all(root, "push", &json!({"before":moved}), &scopes())?
            .values()
            .all(|selected| *selected)
    );
    assert!(glob_specs(["!src/**"]).is_err());
    Ok(())
}

#[test]
fn pr_uses_checked_out_merge_parent_and_not_stale_event_base() -> Result<()> {
    let (fixture, base) = repository()?;
    let root = fixture.root();
    checked_git(root, &["switch", "-qc", "feature"])?;
    fixture.write("README.md", "PR docs\n")?;
    commit(root, "docs")?;
    checked_git(root, &["switch", "-q", "main"])?;
    fixture.write("src/nested/code.rs", "advanced main\n")?;
    let main = commit(root, "advance")?;
    checked_git(root, &["merge", "-q", "--no-ff", "feature", "-m", "merge"])?;
    let payload = json!({"pull_request":{"base":{"sha":base}}});
    assert!(!select_all(root, "pull_request", &payload, &scopes())?["source"]);
    assert!(
        !select_all(
            root,
            "merge_group",
            &json!({"merge_group":{"base_sha":main}}),
            &scopes()
        )?["source"]
    );
    assert!(
        select_all(
            root,
            "merge_group",
            &json!({"merge_group":{"base_sha":base}}),
            &scopes()
        )?["source"]
    );
    Ok(())
}

fn operation(paths: &[&str], command: &str) -> String {
    json!([{"name":"scope","paths":paths,"command":command}]).to_string()
}

fn local(root: &Path, base: &str, head: &str, source: String) -> Result<u8> {
    changed_validation(root, &["commits".into(), base.into(), head.into(), source])
}

#[test]
fn commands_are_literal_and_propagate_real_shell_failures() -> Result<()> {
    let (fixture, base) = repository()?;
    let root = fixture.root();
    fixture.write("literalXname", "unrelated")?;
    let unrelated = commit(root, "unrelated")?;
    assert_eq!(
        local(
            root,
            &base,
            &unrelated,
            operation(&["literal*name"], "exit 91")
        )?,
        0
    );
    fixture.write("literal*name", "changed")?;
    let head = commit(root, "literal")?;
    assert_eq!(
        local(
            root,
            &unrelated,
            &head,
            operation(&["literal*name"], "exit 7")
        )?,
        7
    );
    assert_eq!(
        local(
            root,
            &unrelated,
            &head,
            operation(&["literal*name"], "false | true")
        )?,
        1
    );
    assert!(
        local(
            root,
            &base,
            &unrelated,
            operation(&["literal*name"], "exit 7")
        )
        .is_err()
    );
    assert!(local(root, &"1".repeat(40), &head, operation(&["src"], "exit 7")).is_err());
    for path in ["", "/absolute", "src/../other", "./src", "src/", "a\0b"] {
        assert!(local(root, &base, &head, operation(&[path], "exit 7")).is_err());
    }
    assert!(operations("[]").is_err());
    assert!(
        operations(&json!([{"name":"x","paths":["src"],"command":"true","typo":1}]).to_string())
            .is_err()
    );
    assert!(operations(&json!([{"name":"x","paths":["src"],"command":"true"},{"name":"x","paths":["src"],"command":"true"}]).to_string()).is_err());
    Ok(())
}

#[test]
fn workflow_changes_qualify_all_declared_commands_and_missing_host_history_qualifies() -> Result<()>
{
    let (fixture, base) = repository()?;
    let root = fixture.root();
    fixture.write(".github/workflows/check.yml", "changed contract")?;
    let head = commit(root, "workflow")?;
    assert_eq!(local(root, &base, &head, operation(&["src"], "exit 7"))?, 7);
    let event = fixture.write("event.json", "{}")?;
    let file = event.to_str().ok_or("non-UTF8 path")?;
    for name in [
        "workflow_dispatch",
        "schedule",
        "pull_request",
        "merge_group",
        "push",
    ] {
        assert_eq!(
            changed_validation(
                root,
                &[
                    "github".into(),
                    name.into(),
                    file.into(),
                    head.clone(),
                    operation(&["src"], "exit 7")
                ]
            )?,
            7
        );
    }
    Ok(())
}

#[test]
fn shallow_pr_fetches_the_real_parent_and_qualifies_independent_operations() -> Result<()> {
    let (fixture, base) = repository()?;
    let root = fixture.root();
    checked_git(root, &["switch", "-qc", "feature"])?;
    fixture.write("README.md", "PR docs\n")?;
    commit(root, "docs")?;
    checked_git(root, &["switch", "-q", "main"])?;
    fixture.write("src/nested/code.rs", "advanced main\n")?;
    commit(root, "advance")?;
    checked_git(root, &["merge", "-q", "--no-ff", "feature", "-m", "merge"])?;
    let head = checked_git(root, &["rev-parse", "HEAD"])?.trim().to_owned();
    let clone = Fixture::create()?;
    let source = format!("file://{}", root.display());
    checked_git(
        clone.root(),
        &["clone", "-q", "--depth=1", &source, "checkout"],
    )?;
    let checkout = clone.root().join("checkout");
    let event = clone.write(
        "event.json",
        &json!({"pull_request":{"base":{"sha":base}}}).to_string(),
    )?;
    let ops = json!([
        {"name":"unaffected","paths":["src"],"command":"exit 91"},
        {"name":"changed","paths":["README.md"],"command":"exit 7"}
    ])
    .to_string();
    assert_eq!(
        changed_validation(
            &checkout,
            &[
                "github".into(),
                "pull_request".into(),
                event.to_str().ok_or("non-UTF8 path")?.into(),
                head,
                ops
            ]
        )?,
        7
    );
    Ok(())
}
