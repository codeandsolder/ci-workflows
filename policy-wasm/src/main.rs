mod cache;
use ci_policy::calendar;
mod cargo_affected;
mod checklist_labels;
mod ci_plan;
mod clones;
mod concurrency;
mod dependency_report;
mod expressions;
mod fleet_dependency;
mod impact_plan;
mod impact_report;
mod impact_types;
mod merge_gate;
mod native_automerge;
mod provider_pin;
mod quarantine;
mod renovate_config;
mod renovate_recheck;
mod runner_admission;
mod rust_tests;
mod shell;
mod stable_review;
mod strict_pin;
mod suite_plan;
mod suite_types;
#[cfg(all(test, not(target_os = "wasi")))]
#[path = "../tests/native/fixture.rs"]
mod test_fixture;
mod toolchain;
mod upstream_health;
mod upstream_outcome;
mod upstream_policy;
mod workflow;
mod workflow_inputs;
mod workspace;
mod yaml;

use std::{env, error::Error, path::Path, process::ExitCode};

// JSON-input policies share the portable module but require no checkout
// filesystem traversal or additional native arguments.
fn dispatch_stdin_policy(policy: &str) -> Result<bool, Box<dyn Error>> {
    match policy {
        "impact-analysis" | "impact-timings" | "impact-coverage-summary" => {
            impact_report::execute(policy)?;
            return Ok(true);
        }
        "provider-pin" => {
            provider_pin::execute()?;
            return Ok(true);
        }
        "merge-gate" => {
            merge_gate::execute()?;
            return Ok(true);
        }
        "toolchain" => {
            toolchain::execute()?;
            return Ok(true);
        }
        "ci-contract" => {
            workflow_inputs::execute()?;
            return Ok(true);
        }
        "ci-plan" | "ci-verify" => {
            ci_plan::execute(policy)?;
            return Ok(true);
        }
        "cargo-affected-plan" | "cargo-affected-args" => {
            cargo_affected::decide(policy)?;
            return Ok(true);
        }
        "strict-policy-pin" => {
            strict_pin::execute()?;
            return Ok(true);
        }
        "fleet-dependency" => {
            fleet_dependency::execute()?;
            return Ok(true);
        }
        "native-automerge" => {
            native_automerge::execute()?;
            return Ok(true);
        }
        "renovate-recheck" => {
            renovate_recheck::execute()?;
            return Ok(true);
        }
        "runner-admission" => {
            runner_admission::execute()?;
            return Ok(true);
        }
        "stable-release-parse" | "stable-release-plan" => {
            stable_review::execute(policy)?;
            return Ok(true);
        }
        "clones-annotation-diff" => {
            clones::emit_proof()?;
            return Ok(true);
        }
        "upstream-ci-paths"
        | "upstream-generated-paths"
        | "upstream-claim"
        | "upstream-observation"
        | "upstream-releases" => {
            upstream_policy::execute(policy)?;
            return Ok(true);
        }
        "upstream-health" => {
            upstream_health::execute()?;
            return Ok(true);
        }
        "upstream-outcome" => {
            upstream_outcome::execute()?;
            return Ok(true);
        }
        "quarantine-publications" | "quarantine-security-plan" => {
            quarantine::transport_plan(policy)?;
            return Ok(true);
        }
        "quarantine-diff" => {
            quarantine::diff()?;
            return Ok(true);
        }
        "quarantine-security" => {
            quarantine::security()?;
            return Ok(true);
        }
        "quarantine-age" => {
            quarantine::age()?;
            return Ok(true);
        }
        _ => {}
    }
    Ok(false)
}

fn dispatch_checkout_policy(root: &Path, policy: &str) -> Result<bool, Box<dyn Error>> {
    match policy {
        "impact-suites" | "impact-assets" | "impact-coverage-args" | "impact-baseline" => {
            impact_plan::execute(root, policy)?;
        }
        "strict-suite-plan" | "plain-suite-plan" => suite_plan::execute(root, policy)?,
        "dependency-directories" | "dependency-report" => dependency_report::execute(root, policy)?,
        "renovate-config" => renovate_config::execute(root)?,
        "source-command" => cache::source_command(root)?,
        _ => return Ok(false),
    }
    Ok(true)
}

fn run() -> Result<ExitCode, Box<dyn Error>> {
    let mut args = env::args().skip(1);
    let (Some(policy), Some(root)) = (args.next(), args.next()) else {
        return Err("usage: ci-policy concurrency|sccache ROOT [STRICT_REF]".into());
    };
    let root = Path::new(&root);
    if dispatch_checkout_policy(root, &policy)? || dispatch_stdin_policy(&policy)? {
        return Ok(ExitCode::SUCCESS);
    }
    if policy == "checklist-labels" {
        let (Some(template), Some(workflow), Some(heading), Some(key), None) = (
            args.next(),
            args.next(),
            args.next(),
            args.next(),
            args.next(),
        ) else {
            return Err(
                "usage: ci-policy checklist-labels ROOT TEMPLATE WORKFLOW HEADING VARIABLE".into(),
            );
        };
        let issues = checklist_labels::inspect(root, &template, &workflow, &heading, &key)?;
        if issues.is_empty() {
            println!("Shared CI: checklist labels match the PR template");
            return Ok(ExitCode::SUCCESS);
        }
        for issue in issues {
            eprintln!("ci-policy: {issue}");
        }
        return Ok(ExitCode::from(1));
    }
    if policy == "clones" {
        let (Some(scan), Some(production), Some(testing), None) =
            (args.next(), args.next(), args.next(), args.next())
        else {
            return Err("usage: ci-policy clones ROOT SCAN_ROOT PROD_TOKENS TEST_TOKENS".into());
        };
        clones::classify(
            root,
            Path::new(&scan),
            production.parse()?,
            testing.parse()?,
        )?;
        return Ok(ExitCode::SUCCESS);
    }
    let strict_ref = if policy == "sccache" {
        args.next()
    } else {
        None
    };
    let repository = if policy == "sccache" {
        args.next().unwrap_or_default()
    } else {
        String::new()
    };
    if args.next().is_some() {
        return Err("unexpected workflow policy argument".into());
    }
    let paths = workspace::workflow_paths(root)?;
    let (problems, success, failure) = match policy.as_str() {
        "concurrency" => (
            concurrency::inspect(root, paths)?,
            "Shared CI: workflows satisfy cancellation and portable runner policy",
            "Shared CI: workflow policy failures:",
        ),
        "sccache" => (
            cache::inspect(
                root,
                strict_ref.as_deref().filter(|value| !value.is_empty()),
                &repository,
                paths,
            )?,
            "ci-workflows: every detected Rust CI job uses canonical sccache",
            "ci-workflows: Rust CI sccache policy violations:",
        ),
        _ => return Err(format!("unknown policy: {policy}").into()),
    };
    if problems.is_empty() {
        println!("{success}");
        Ok(ExitCode::SUCCESS)
    } else {
        println!("{failure}");
        for problem in problems {
            println!("- {problem}");
        }
        Ok(ExitCode::from(1))
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(error) => {
            eprintln!("ci-policy: {error}");
            ExitCode::from(2)
        }
    }
}
