//! Immutable routine CI invocation plan. No host process execution in WASM.
use crate::{
    expressions::{Value, condition, evaluate},
    workflow::{full_sha, pinned, triggers},
    yaml::{Node, field, get, parse, scalar},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
};

#[derive(Deserialize)]
struct Request {
    base: String,
    head: String,
    branch: String,
    workflows: BTreeMap<String, String>,
    toolchain_manifest: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Kind {
    SourceQuality,
    CloneRegression,
    Quarantine,
    WorkflowConcurrency,
    StrictRust,
    RustSccache,
    RustDependencyGate,
    MergeGate,
}

impl Kind {
    fn from_uses(uses: &str) -> Option<(Self, &str, &str)> {
        let (path, revision) = uses.rsplit_once('@')?;
        if !full_sha(revision) {
            return None;
        }
        let (repo, workflow) = path.split_once("/.github/workflows/")?;
        let kind = match (repo, workflow) {
            ("codeandsolder/ci-workflows", "source-quality.yml") => Self::SourceQuality,
            ("codeandsolder/ci-workflows", "clone-regression.yml") => Self::CloneRegression,
            ("codeandsolder/ci-workflows", "workflow-concurrency.yml") => Self::WorkflowConcurrency,
            ("codeandsolder/ci-workflows", "rust-sccache.yml") => Self::RustSccache,
            ("codeandsolder/ci-workflows", "rust-dependency-gate.yml") => Self::RustDependencyGate,
            ("codeandsolder/ci-workflows", "merge-gate.yml") => Self::MergeGate,
            ("codeandsolder/rust-skills2", "strict-rust.yml") => Self::StrictRust,
            _ => return None,
        };
        Some((kind, repo, revision))
    }
}

#[derive(Debug, Deserialize, PartialEq, Eq, Serialize)]
struct Invocation {
    id: String,
    kind: Kind,
    repository: String,
    #[serde(rename = "ref")]
    revision: String,
    options: BTreeMap<String, String>,
    needs: Vec<String>,
}

#[derive(Debug, Deserialize, PartialEq, Eq, Serialize)]
struct Plan {
    format: u32,
    base: String,
    head: String,
    branch: String,
    jobs: Vec<Invocation>,
    skipped: BTreeMap<String, String>,
    toolchain: Option<String>,
}

fn mapping<'a, 'b>(node: &'a Node<'b>) -> Result<&'a saphyr::Mapping<'b>, String> {
    node.as_mapping()
        .ok_or_else(|| "expected YAML mapping".into())
}

fn key<'a>(node: &'a Node<'_>) -> Result<&'a str, String> {
    scalar(node).ok_or_else(|| "expected scalar YAML value".into())
}

fn options(node: Option<&Node<'_>>) -> Result<BTreeMap<String, String>, String> {
    node.map_or_else(
        || Ok(BTreeMap::new()),
        |node| {
            mapping(node)?
                .iter()
                .map(|(name, value)| {
                    let value = key(value)?;
                    if value.contains("${{") {
                        return Err("unresolved reusable workflow input expression".into());
                    }
                    Ok((key(name)?.into(), value.into()))
                })
                .collect()
        },
    )
}

fn pattern_matches(pattern: &str, branch: &str) -> Result<bool, String> {
    // Literal names and the common Actions * and ** globs. Unsupported glob
    // metacharacters must not incorrectly exclude a required workflow.
    let mut expression = String::from("^");
    let mut chars = pattern.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '*' if chars.next_if_eq(&'*').is_some() => expression.push_str(".*"),
            '*' => expression.push_str("[^/]*"),
            '?' | '+' | '[' | ']' | '\\' => {
                return Err(format!("unsupported branch glob: {pattern}"));
            }
            _ => expression.push_str(&regex::escape(&character.to_string())),
        }
    }
    expression.push('$');
    Ok(regex::Regex::new(&expression)
        .map_err(|error| error.to_string())?
        .is_match(branch))
}

fn branch_patterns(node: &Node<'_>, branch: &str, initial: bool) -> Result<bool, String> {
    let mut matched = initial;
    for pattern in node.as_vec().ok_or("expected branch pattern sequence")? {
        let value = key(pattern)?;
        let (negative, pattern) = value
            .strip_prefix('!')
            .map_or((false, value), |value| (true, value));
        if initial && negative {
            return Err("negative patterns in branches-ignore are unsupported".into());
        }
        if pattern_matches(pattern, branch)? {
            matched = !negative && !initial;
        }
    }
    Ok(matched)
}

fn push_matches(doc: &Node<'_>, branch: &str) -> Result<bool, String> {
    mapping(doc)?;
    let on = get(doc, "on").ok_or("workflow missing on declaration")?;
    if on.as_mapping().is_none() && on.as_vec().is_none() && scalar(on).is_none() {
        return Err("invalid workflow trigger declaration".into());
    }
    let events = triggers(doc);
    let Some(settings) = events.get("push") else {
        return Ok(false);
    };
    let Some(settings) = settings else {
        return Ok(true);
    };
    if settings.is_null()
        || scalar(settings).is_some_and(|s| s.is_empty() || s == "null" || s == "~")
    {
        return Ok(true);
    }
    let settings = mapping(settings)?;
    for name in settings.keys() {
        match key(name)? {
            "branches" | "branches-ignore" | "tags" | "tags-ignore" => (),
            other => return Err(format!("unsupported push filter: {other}")),
        }
    }
    let settings = events["push"].ok_or("missing push settings")?;
    let include = get(settings, "branches");
    let exclude = get(settings, "branches-ignore");
    match (include, exclude) {
        (Some(_), Some(_)) => Err("conflicting branch filters".into()),
        (Some(patterns), None) => branch_patterns(patterns, branch, false),
        (None, Some(patterns)) => branch_patterns(patterns, branch, true),
        (None, None) => {
            Ok(get(settings, "tags").is_none() && get(settings, "tags-ignore").is_none())
        }
    }
}

fn dependencies(job: &Node<'_>, path: &str) -> Result<Vec<String>, String> {
    let Some(needs) = get(job, "needs") else {
        return Ok(Vec::new());
    };
    let names = match needs.as_vec() {
        Some(nodes) => nodes.iter().map(key).collect::<Result<Vec<_>, _>>()?,
        None => vec![key(needs)?],
    };
    Ok(names.iter().map(|name| format!("{path}:{name}")).collect())
}

fn inline_quarantine<'a, 'b>(
    job: &'a Node<'_>,
    context: &BTreeMap<&'b str, Value<'b>>,
) -> Result<&'a str, String> {
    const PREFIX: &str = "codeandsolder/ci-workflows/.github/actions/cargo-release-quarantine@";
    let steps = get(job, "steps")
        .and_then(Node::as_vec)
        .ok_or("unsupported inline job")?;
    let [checkout, quarantine] = steps.as_slice() else {
        return Err(
            "unsupported inline job: only checkout + canonical quarantine is recognized".into(),
        );
    };
    if !field(checkout, "uses").is_some_and(|uses| pinned(uses, "actions/checkout@"))
        || get(checkout, "if").is_some()
    {
        return Err("unrecognized quarantine checkout".into());
    }
    for step in [checkout, quarantine] {
        for name in mapping(step)?.keys() {
            if !matches!(key(name)?, "name" | "id" | "uses" | "with") {
                return Err("unsupported quarantine step field".into());
            }
        }
    }
    if let Some(inputs) = get(checkout, "with") {
        for (name, value) in mapping(inputs)? {
            match key(name)? {
                "fetch-depth" if key(value)?.parse::<u32>().is_ok() => (),
                "persist-credentials" if matches!(key(value)?, "true" | "false") => (),
                _ => return Err("unsupported quarantine checkout override".into()),
            }
        }
    }
    let uses = field(quarantine, "uses").ok_or("missing quarantine action")?;
    let revision = uses
        .strip_prefix(PREFIX)
        .filter(|sha| full_sha(sha))
        .ok_or("unrecognized quarantine action")?;
    if get(quarantine, "if").is_some()
        || get(quarantine, "continue-on-error").is_some()
        || get(job, "continue-on-error").is_some()
    {
        return Err("conditional or advisory quarantine unsupported".into());
    }
    let with = get(quarantine, "with").ok_or("missing quarantine inputs")?;
    if field(with, "hours") != Some("72")
        || field(with, "lockfile").is_some_and(|value| value != "auto")
    {
        return Err("noncanonical quarantine inputs".into());
    }
    for name in mapping(with)?.keys() {
        if !matches!(key(name)?, "hours" | "lockfile" | "base-ref") {
            return Err("unrecognized quarantine input".into());
        }
    }
    let base = field(with, "base-ref").ok_or("missing quarantine base-ref")?;
    let resolved = if base.trim_start().starts_with("${{") {
        evaluate(base, context)?
    } else {
        Value::Text(base)
    };
    if Some(&resolved) != context.get("github.event.before") {
        return Err("quarantine base-ref must resolve to the immutable push baseline".into());
    }
    Ok(revision)
}

// The terminal gate only consumes the scheduler's completed dependency
// outcomes. The local scheduler stops on any failed dependency, so every
// dependency admitted to this operation has succeeded. The pinned gate
// implementation still validates the full expected-results contract.
fn merge_gate_options(job: &Node<'_>) -> Result<BTreeMap<String, String>, String> {
    if !matches!(
        field(job, "if").map(str::trim),
        Some("always()" | "${{ always() }}")
    ) {
        return Err("merge gate requires canonical always() condition".into());
    }
    let inputs = get(job, "with").ok_or("missing merge gate inputs")?;
    if mapping(inputs)?.len() != 2
        || field(inputs, "needs-json").map(str::trim) != Some("${{ toJSON(needs) }}")
    {
        return Err("merge gate requires native needs JSON".into());
    }
    let expected = field(inputs, "expected-results").ok_or("missing merge gate expectations")?;
    if expected.contains("${{") {
        return Err("dynamic merge gate expectations are unsupported".into());
    }
    let node = get(job, "needs").ok_or("merge gate requires dependencies")?;
    let names = match node.as_vec() {
        Some(nodes) => nodes.iter().map(key).collect::<Result<Vec<_>, _>>()?,
        None => vec![key(node)?],
    };
    let mut needs = BTreeMap::new();
    for name in names {
        if needs
            .insert(
                name,
                serde_json::json!({"result": "success", "outputs": {}}),
            )
            .is_some()
        {
            return Err("duplicate merge gate dependency".into());
        }
    }
    if needs.is_empty() {
        return Err("merge gate requires dependencies".into());
    }
    Ok(BTreeMap::from([
        (
            "needs-json".into(),
            serde_json::to_string(&needs).map_err(|error| error.to_string())?,
        ),
        ("expected-results".into(), expected.into()),
    ]))
}

fn invocation(
    path: &str,
    name: &str,
    job: &Node<'_>,
    context: &BTreeMap<&str, Value<'_>>,
) -> Result<Invocation, String> {
    for name in mapping(job)?.keys() {
        match key(name)? {
            "name" | "if" | "uses" | "with" | "needs" | "runs-on" | "timeout-minutes"
            | "permissions" | "steps" => (),
            other => return Err(format!("unsupported job field {other}")),
        }
    }
    let (kind, repository, revision, options) = if let Some(uses) = field(job, "uses") {
        let (kind, repo, revision) = Kind::from_uses(uses)
            .ok_or_else(|| format!("unsupported or mutable reusable workflow {uses}"))?;
        let inputs = if kind == Kind::MergeGate {
            merge_gate_options(job)?
        } else {
            options(get(job, "with"))?
        };
        (kind, repo, revision, inputs)
    } else {
        (
            Kind::Quarantine,
            "codeandsolder/ci-workflows",
            inline_quarantine(job, context)?,
            BTreeMap::new(),
        )
    };
    Ok(Invocation {
        id: format!("{path}:{name}"),
        kind,
        repository: repository.into(),
        revision: revision.into(),
        options,
        needs: dependencies(job, path)?,
    })
}

fn plan(request: Request) -> Result<Plan, String> {
    if !full_sha(&request.base)
        || !full_sha(&request.head)
        || request.branch.is_empty()
        || request.base == "0".repeat(40)
    {
        return Err("routine publication requires exact existing base/head SHAs and branch".into());
    }
    let ref_name = format!("refs/heads/{}", request.branch);
    let context = BTreeMap::from([
        ("github.event_name", Value::Text("push")),
        ("github.ref_type", Value::Text("branch")),
        ("github.ref", Value::Text(&ref_name)),
        ("github.ref_name", Value::Text(&request.branch)),
        ("github.event.before", Value::Text(&request.base)),
        ("github.event.merge_group.base_sha", Value::Text("")),
        ("github.event.pull_request.base.sha", Value::Text("")),
        ("github.sha", Value::Text(&request.head)),
        ("github.event.deleted", Value::Bool(false)),
        ("github.event.created", Value::Bool(false)),
    ]);
    let mut jobs = Vec::new();
    let mut skipped = BTreeMap::new();
    for (path, source) in &request.workflows {
        let doc = parse(source).map_err(|error| format!("{path}: {error}"))?;
        if !push_matches(&doc, &request.branch).map_err(|error| format!("{path}: {error}"))? {
            skipped.insert(path.clone(), "workflow not triggered by branch push".into());
            continue;
        }
        // Workflow-level environment/defaults change execution semantics.
        for field in ["env", "defaults"] {
            if get(&doc, field).is_some() {
                return Err(format!("{path}: unsupported workflow-level {field}"));
            }
        }
        let entries = mapping(get(&doc, "jobs").ok_or_else(|| format!("{path}: missing jobs"))?)?;
        for (name, job) in entries {
            let name = key(name)?;
            let id = format!("{path}:{name}");
            let merge_gate = field(job, "uses")
                .and_then(Kind::from_uses)
                .is_some_and(|(kind, _, _)| kind == Kind::MergeGate);
            if !merge_gate
                && let Some(value) = get(job, "if")
                && !condition(key(value)?, &context).map_err(|error| format!("{id}: {error}"))?
            {
                skipped.insert(id, "job condition false for branch push".into());
                continue;
            }
            jobs.push(
                invocation(path, name, job, &context).map_err(|error| format!("{id}: {error}"))?,
            );
        }
    }
    // Stable topological order, independent of YAML job ordering. Never
    // misrepresent jobs which depend on skipped or unsupported work.
    let mut ordered = Vec::new();
    let mut done = BTreeSet::new();
    while !jobs.is_empty() {
        let index = jobs
            .iter()
            .enumerate()
            .filter(|(_, job)| job.needs.iter().all(|id| done.contains(id)))
            .min_by_key(|(_, job)| (job.kind, &job.id))
            .map(|(index, _)| index)
            .ok_or("cyclic or unavailable job dependency")?;
        let job = jobs.remove(index);
        if !done.insert(job.id.clone()) {
            return Err("duplicate job identity".into());
        }
        ordered.push(job);
    }
    if ordered.is_empty() {
        return Err("no routine validation invocations".into());
    }
    let toolchain = request
        .toolchain_manifest
        .as_deref()
        .map(crate::toolchain::channel)
        .transpose()?;
    Ok(Plan {
        format: 1,
        base: request.base,
        head: request.head,
        branch: request.branch,
        jobs: ordered,
        skipped,
        toolchain,
    })
}

#[derive(Deserialize)]
struct Evidence {
    request: Request,
    plan: Plan,
    base: String,
    head: String,
    results: BTreeMap<String, bool>,
    compiler: Option<String>,
}

fn verify(evidence: Evidence) -> Result<(), String> {
    if plan(evidence.request)? != evidence.plan {
        return Err("execution evidence does not match the candidate workflow plan".into());
    }
    if evidence.plan.format != 1
        || evidence.base != evidence.plan.base
        || evidence.head != evidence.plan.head
        || evidence.compiler != evidence.plan.toolchain
    {
        return Err("evidence revision differs from plan".into());
    }
    let expected: BTreeSet<_> = evidence
        .plan
        .jobs
        .iter()
        .map(|job| job.id.as_str())
        .collect();
    if expected.is_empty()
        || expected.len() != evidence.plan.jobs.len()
        || !expected
            .iter()
            .all(|id| evidence.results.get(*id) == Some(&true))
        || evidence.results.len() != expected.len()
    {
        return Err("incomplete or unsuccessful CI execution evidence".into());
    }
    Ok(())
}

pub fn execute(policy: &str) -> Result<(), Box<dyn std::error::Error>> {
    match policy {
        "ci-plan" => {
            let request = serde_json::from_reader(io::stdin().lock())?;
            serde_json::to_writer(io::stdout().lock(), &plan(request)?)?;
        }
        "ci-verify" => {
            verify(serde_json::from_reader(io::stdin().lock())?)?;
            println!(r#"{{"verified":true}}"#);
        }
        _ => return Err("unknown CI planning operation".into()),
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/native/ci_plan.rs"]
mod tests;

mod native {
    use super::{BTreeMap, Deserialize, Evidence, Plan, Request, full_sha, io, plan, verify};
    use crate::process::git;
    use std::{error::Error, fs, path::Path};

    struct TreeEntry {
        mode: String,
        kind: String,
        object: String,
        name: String,
    }

    fn entries(root: &Path, head: &str, directory: &str) -> Result<Vec<TreeEntry>, Box<dyn Error>> {
        git(root, ["ls-tree", "-r", "-z", head, "--", directory])?
            .split('\0')
            .filter(|entry| !entry.is_empty())
            .map(|entry| {
                let (meta, name) = entry.split_once('\t').ok_or("Invalid Git tree entry")?;
                let mut fields = meta.split(' ');
                let (Some(mode), Some(kind), Some(object), None) =
                    (fields.next(), fields.next(), fields.next(), fields.next())
                else {
                    return Err("Invalid Git tree entry metadata".into());
                };
                Ok(TreeEntry {
                    mode: mode.into(),
                    kind: kind.into(),
                    object: object.into(),
                    name: name.into(),
                })
            })
            .collect()
    }

    fn blob(root: &Path, entry: &TreeEntry) -> Result<String, Box<dyn Error>> {
        if !matches!(entry.mode.as_str(), "100644" | "100755")
            || entry.kind != "blob"
            || !full_sha(&entry.object)
        {
            return Err(format!("CI input must be a tracked regular file: {}", entry.name).into());
        }
        git(root, ["cat-file", "blob", &entry.object])
    }

    fn request(
        root: &Path,
        base: &str,
        head: &str,
        branch: &str,
    ) -> Result<Request, Box<dyn Error>> {
        for sha in [base, head] {
            if !full_sha(sha)
                || git(
                    root,
                    ["rev-parse", "--verify", &format!("{sha}^{{commit}}")],
                )?
                .trim()
                    != sha
            {
                return Err("CI planning requires immutable base and head commit SHAs".into());
            }
        }
        git(root, ["check-ref-format", &format!("refs/heads/{branch}")])?;
        git(root, ["merge-base", "--is-ancestor", base, head])?;
        let mut workflows = BTreeMap::new();
        for entry in entries(root, head, ".github/workflows")? {
            if let Some(name) = entry.name.strip_prefix(".github/workflows/")
                && !name.contains('/')
                && matches!(
                    Path::new(name).extension().and_then(|ext| ext.to_str()),
                    Some("yml" | "yaml")
                )
            {
                let body = blob(root, &entry)?;
                workflows.insert(entry.name, body);
            }
        }
        if !entries(root, head, "rust-toolchain")?.is_empty() {
            return Err("use a native rust-toolchain.toml rather than rust-toolchain".into());
        }
        let toolchain = entries(root, head, "rust-toolchain.toml")?;
        let toolchain_manifest = match toolchain.as_slice() {
            [] => None,
            [entry] if entry.name == "rust-toolchain.toml" => Some(blob(root, entry)?),
            _ => return Err("rust-toolchain.toml must be a tracked regular file".into()),
        };
        Ok(Request {
            base: base.into(),
            head: head.into(),
            branch: branch.into(),
            workflows,
            toolchain_manifest,
        })
    }

    #[derive(Deserialize)]
    struct Report {
        plan: Plan,
        base: String,
        head: String,
        results: BTreeMap<String, bool>,
        compiler: Option<String>,
    }

    fn verify_report(root: &Path, report: Report) -> Result<(), Box<dyn Error>> {
        if git(root, ["rev-parse", "HEAD"])?.trim() != report.head {
            return Err("validation evidence is for a different HEAD".into());
        }
        let request = request(root, &report.base, &report.head, &report.plan.branch)?;
        verify(Evidence {
            request,
            plan: report.plan,
            base: report.base,
            head: report.head,
            results: report.results,
            compiler: report.compiler,
        })?;
        Ok(())
    }

    pub(super) fn run(root: &Path, args: &[String]) -> Result<(), Box<dyn Error>> {
        match args {
            [mode, base, head, branch] if mode == "plan" => {
                serde_json::to_writer(
                    io::stdout().lock(),
                    &plan(request(root, base, head, branch)?)?,
                )?;
                println!();
            }
            [mode, report] if mode == "verify" => {
                verify_report(root, serde_json::from_slice(&fs::read(report)?)?)?;
                println!("{}", serde_json::json!({"verified":true}));
            }
            _ => return Err("Expected plan BASE HEAD BRANCH or verify REPORT".into()),
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::test_fixture::Fixture;

        fn commit(root: &Path, message: &str) -> Result<String, Box<dyn Error>> {
            git(root, ["add", "-A"])?;
            git(root, ["commit", "-qm", message])?;
            Ok(git(root, ["rev-parse", "HEAD"])?.trim().to_owned())
        }

        #[test]
        fn committed_git_inputs_and_evidence_cannot_be_substituted_by_dirty_text()
        -> Result<(), Box<dyn Error>> {
            let fixture = Fixture::create()?;
            let root = fixture.root();
            git(root, ["init", "-qb", "main"])?;
            git(root, ["config", "user.name", "CI fixture"])?;
            git(root, ["config", "user.email", "fixture@example.invalid"])?;
            git(root, ["config", "commit.gpgsign", "false"])?;
            fixture.write("README.md", "test")?;
            fixture.write(
                "rust-toolchain.toml",
                "[toolchain]\nchannel='nightly-2026-11-26'",
            )?;
            let base = commit(root, "base")?;
            let pin = "a".repeat(40);
            fixture.write(".github/workflows/unconventional.yaml",&format!("name: CI\non: push\njobs:\n  policy:\n    uses: codeandsolder/ci-workflows/.github/workflows/workflow-concurrency.yml@{pin}\n"))?;
            let head = commit(root, "workflow")?;
            fixture.write(
                ".github/workflows/unconventional.yaml",
                "invalid dirty workflow",
            )?;
            let expected = plan(request(root, &base, &head, "main")?)?;
            let report = Report {
                base: base.clone(),
                head: head.clone(),
                compiler: expected.toolchain.clone(),
                results: expected
                    .jobs
                    .iter()
                    .map(|job| (job.id.clone(), true))
                    .collect(),
                plan: expected,
            };
            verify_report(root, report)?;
            assert!(request(root, &"1".repeat(40), &head, "main").is_err());
            git(root, ["tag", "-am", "annotation", "baseline", &base])?;
            let tag = git(root, ["rev-parse", "baseline"])?;
            assert!(request(root, tag.trim(), &head, "main").is_err());
            fs::write(
                root.join(".github/workflows/unconventional.yaml"),
                [0xff, 0xfe],
            )?;
            let invalid = commit(root, "non UTF-8")?;
            assert!(request(root, &base, &invalid, "main").is_err());
            fs::remove_file(root.join("rust-toolchain.toml"))?;
            std::os::unix::fs::symlink("README.md", root.join("rust-toolchain.toml"))?;
            fixture.write(".github/workflows/unconventional.yaml",&format!("name: CI\non: push\njobs:\n  policy:\n    uses: codeandsolder/ci-workflows/.github/workflows/workflow-concurrency.yml@{pin}\n"))?;
            let symlink = commit(root, "symlink")?;
            assert!(request(root, &base, &symlink, "main").is_err());
            Ok(())
        }
    }
}

pub fn native_cli(
    root: &std::path::Path,
    args: &[String],
) -> Result<(), Box<dyn std::error::Error>> {
    native::run(root, args)
}
