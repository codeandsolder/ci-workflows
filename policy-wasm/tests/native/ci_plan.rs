use super::*;

const PIN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BASE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const HEAD: &str = "cccccccccccccccccccccccccccccccccccccccc";

fn shared(kind: &str) -> String {
    format!("codeandsolder/ci-workflows/.github/workflows/{kind}.yml@{PIN}")
}

fn document(jobs: &str, trigger: &str) -> String {
    format!("name: CI\non: {trigger}\njobs:\n{jobs}")
}

fn call(kind: &str) -> String {
    format!("  {kind}:\n    uses: {}\n", shared(kind))
}

fn request<const N: usize>(workflows: [(&str, String); N]) -> Request {
    Request {
        base: BASE.into(),
        head: HEAD.into(),
        branch: "main".into(),
        workflows: workflows
            .into_iter()
            .map(|(name, body)| (name.into(), body))
            .collect(),
        toolchain_manifest: None,
    }
}

fn one(jobs: &str) -> Result<Plan, String> {
    plan(request([("ci.yml", document(jobs, "push"))]))
}

#[test]
fn branch_workflows_preserve_commands_anchors_conditions_and_dependencies() -> Result<(), String> {
    let source = r"  test:
    needs: policy
    uses: SHARED_RUST
    with:
      command: |
        cargo test --locked
        cargo doc --locked
  policy:
    uses: SHARED_QUALITY
    with: &options
      shell-format: true
  other:
    uses: SHARED_QUALITY
    with: *options
  release:
    if: github.event_name == 'workflow_dispatch' || (github.event_name == 'push' && github.ref_type == 'tag')
    runs-on: ubuntu-latest
    steps:
      - run: never
"
    .replace("SHARED_RUST", &shared("rust-sccache"))
    .replace("SHARED_QUALITY", &shared("source-quality"));
    let result = plan(request([
        (
            ".github/workflows/main.yaml",
            document(&source, "\n  push:\n    branches: [main]\n    tags: ['v*']"),
        ),
        (
            ".github/workflows/custom.yml",
            document(&call("clone-regression"), "push"),
        ),
        (
            ".github/workflows/releases.yml",
            document(
                "  publish:\n    runs-on: ubuntu-latest\n    steps:\n      - run: never\n",
                "\n  push:\n    tags: ['v[0-9]+']",
            ),
        ),
    ]))?;
    assert_eq!(
        result.jobs.iter().map(|job| job.kind).collect::<Vec<_>>(),
        [
            Kind::SourceQuality,
            Kind::SourceQuality,
            Kind::CloneRegression,
            Kind::RustSccache
        ]
    );
    for job in result.jobs.iter().take(2) {
        assert_eq!(
            job.options.get("shell-format").map(String::as_str),
            Some("true")
        );
    }
    let test = result.jobs.last().ok_or("missing test job")?;
    assert_eq!(
        test.options.get("command").map(String::as_str),
        Some("cargo test --locked\ncargo doc --locked\n")
    );
    assert_eq!(test.needs, [".github/workflows/main.yaml:policy"]);
    assert_eq!(result.skipped.len(), 2);
    Ok(())
}

#[test]
fn unsupported_jobs_mutable_pins_unknown_conditions_and_cycles_fail_closed() {
    let rust = shared("rust-sccache");
    let quality = shared("source-quality");
    for jobs in [
        "  unknown:\n    runs-on: ubuntu-latest\n    steps:\n      - run: cargo test\n".into(),
        format!("  mutable:\n    uses: {}\n", rust.replace(PIN, "main")),
        format!("  expression:\n    if: unknown.value\n    uses: {rust}\n"),
        format!("  a:\n    needs: b\n    uses: {quality}\n  b:\n    needs: a\n    uses: {rust}\n"),
    ] {
        assert!(one(&jobs).is_err(), "{jobs}");
    }
    assert!(
        plan(request([(
            "ci.yml",
            document(&call("source-quality"), "\n  push:\n    paths: [src/**]")
        )]))
        .is_err()
    );
}

#[test]
fn canonical_merge_gate_uses_exact_completed_dependencies() -> Result<(), Box<dyn std::error::Error>>
{
    let gate = r#"  gate:
    if: ${{ !cancelled() }}
    needs: [rust, quality]
    uses: SHARED_GATE
    with:
      needs-json: ${{ toJSON(needs) }}
      expected-results: '[["rust","success"],["quality","success"]]'
"#
    .replace("SHARED_GATE", &shared("merge-gate"));
    let jobs = format!(
        "  rust:\n    uses: {}\n  quality:\n    uses: {}\n",
        shared("rust-sccache"),
        shared("source-quality")
    );
    let result = one(&format!("{gate}{jobs}"))?;
    let terminal = result.jobs.last().ok_or("missing terminal job")?;
    assert_eq!(terminal.kind, Kind::MergeGate);
    assert_eq!(terminal.needs, ["ci.yml:rust", "ci.yml:quality"]);
    let needs: serde_json::Value = serde_json::from_str(&terminal.options["needs-json"])?;
    assert_eq!(
        needs,
        serde_json::json!({"quality":{"result":"success","outputs":{}},"rust":{"result":"success","outputs":{}}})
    );
    for invalid in [
        gate.replace("!cancelled()", "true"),
        gate.replace("toJSON(needs)", "toJSON(github)"),
        gate.replace("[rust, quality]", "[rust, unknown]"),
    ] {
        assert!(one(&format!("{invalid}{jobs}")).is_err());
    }
    Ok(())
}

#[test]
fn branch_globs_are_ordered_and_exclusions_respected() -> Result<(), String> {
    let result = plan(request([
        (
            "all.yml",
            document(
                &call("source-quality"),
                "\n  push:\n    branches: ['**', '!main', main]",
            ),
        ),
        (
            "excluded.yml",
            document(
                &call("clone-regression"),
                "\n  push:\n    branches-ignore: [main]",
            ),
        ),
    ]))?;
    assert_eq!(result.jobs.len(), 1);
    assert_eq!(result.jobs[0].id, "all.yml:source-quality");
    assert_eq!(result.skipped.len(), 1);
    Ok(())
}

#[test]
fn quarantine_requires_the_same_immutable_candidate_and_baseline() -> Result<(), String> {
    let expression = "${{ github.event.merge_group.base_sha || (github.event.before != '0000000000000000000000000000000000000000' && github.event.before) || 'origin/main' }}";
    let job = |base: Option<&str>, checkout: &str| {
        let mut job = format!(
            "  quarantine:\n    runs-on: ubuntu-24.04\n    steps:\n      - uses: actions/checkout@{PIN}\n{checkout}      - uses: codeandsolder/ci-workflows/.github/actions/cargo-release-quarantine@{PIN}\n        with:\n          hours: \"72\"\n          lockfile: auto\n"
        );
        if let Some(base) = base {
            job.push_str("          base-ref: ");
            job.push_str(base);
            job.push('\n');
        }
        job
    };
    for base in ["${{ github.event.before }}", expression, BASE] {
        assert_eq!(one(&job(Some(base), ""))?.jobs[0].kind, Kind::Quarantine);
    }
    for base in [
        None,
        Some("origin/main"),
        Some(HEAD),
        Some("${{ github.event.pull_request.base.sha }}"),
    ] {
        let error = one(&job(base, ""))
            .err()
            .ok_or("invalid baseline was accepted")?;
        assert!(error.contains("quarantine base-ref"), "{error}");
    }
    assert!(
        one(&job(
            Some(expression),
            "        with:\n          ref: main\n"
        ))
        .is_err()
    );
    assert!(one(&call("cargo-release-quarantine")).is_err());
    Ok(())
}

#[test]
fn evidence_must_match_exact_plan_revision_compiler_and_results() -> Result<(), String> {
    let evidence = || -> Result<Evidence, String> {
        let make = || request([("ci.yml", document(&call("source-quality"), "push"))]);
        let plan = plan(make())?;
        let results = plan.jobs.iter().map(|job| (job.id.clone(), true)).collect();
        Ok(Evidence {
            request: make(),
            base: plan.base.clone(),
            head: plan.head.clone(),
            compiler: plan.toolchain.clone(),
            results,
            plan,
        })
    };
    verify(evidence()?)?;
    let mut missing = evidence()?;
    missing.results.clear();
    assert!(verify(missing).is_err());
    let mut failure = evidence()?;
    for value in failure.results.values_mut() {
        *value = false;
    }
    assert!(verify(failure).is_err());
    let mut stale = evidence()?;
    stale.head = BASE.into();
    assert!(verify(stale).is_err());
    let mut wrong_compiler = evidence()?;
    wrong_compiler.compiler = Some("nightly-2026-11-23".into());
    assert!(verify(wrong_compiler).is_err());
    let mut tampered = evidence()?;
    tampered.plan.jobs[0].revision = BASE.into();
    assert!(verify(tampered).is_err());
    let mut empty = evidence()?;
    empty.plan.jobs.clear();
    assert!(verify(empty).is_err());
    Ok(())
}
