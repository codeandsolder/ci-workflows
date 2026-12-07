mod cache;
mod calendar;
mod cargo_affected;
mod checklist_labels;
mod ci_plan;
mod clones;
mod concurrency;
mod expressions;
mod git_validation;
mod language_quality;
mod merge_gate;
mod process;
mod provider_pin;
mod quarantine;
mod renovate_recheck;
mod runner_admission;
mod rust_tests;
mod shell;
mod stable_review;
#[cfg(test)]
#[path = "../tests/native/fixture.rs"]
mod test_fixture;
mod toolchain;
mod workflow;
mod workflow_inputs;
mod workspace;
mod yaml;

use std::{
    env,
    error::Error,
    path::{Path, PathBuf},
    process::ExitCode,
};

// JSON-input policies share the portable module but require no checkout
// filesystem traversal or additional native arguments.
fn dispatch_stdin_policy(policy: &str) -> Result<bool, Box<dyn Error>> {
    match policy {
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
        "quarantine-diff" => {
            quarantine::diff()?;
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

fn native_command(
    policy: &str,
    root: &Path,
    args: &mut impl Iterator<Item = String>,
) -> Result<Option<ExitCode>, Box<dyn Error>> {
    if policy == "merge-gate" {
        return match merge_gate::execute() {
            Ok(()) => Ok(Some(ExitCode::SUCCESS)),
            Err(problem) => {
                eprintln!("Merge gate: {problem}");
                Ok(Some(ExitCode::from(1)))
            }
        };
    }
    match policy {
        "plan-ci" => {
            ci_plan::native_cli(root, &args.collect::<Vec<_>>())?;
            return Ok(Some(ExitCode::SUCCESS));
        }
        "workflow-contract" => {
            workflow_inputs::native_cli(&args.collect::<Vec<_>>())?;
            return Ok(Some(ExitCode::SUCCESS));
        }
        "cargo-affected" => {
            return Ok(Some(ExitCode::from(cargo_affected::native_cli(
                root,
                &args.collect::<Vec<_>>(),
            )?)));
        }
        "verify-provider-pin" => {
            provider_pin::execute(root)?;
            return Ok(Some(ExitCode::SUCCESS));
        }
        "resolve-toolchain" => {
            toolchain::resolve_cli(root, &args.collect::<Vec<_>>())?;
            return Ok(Some(ExitCode::SUCCESS));
        }
        "detect-languages" => {
            language_quality::detect_cli(root, &args.collect::<Vec<_>>())?;
            return Ok(Some(ExitCode::SUCCESS));
        }
        "run-quality" => {
            return Ok(Some(ExitCode::from(language_quality::run_cli(
                root,
                &args.collect::<Vec<_>>(),
            )?)));
        }
        "provider-scope" => {
            git_validation::provider_scope(root)?;
            return Ok(Some(ExitCode::SUCCESS));
        }
        "changed-validation" => {
            return Ok(Some(ExitCode::from(git_validation::changed_validation(
                root,
                &args.collect::<Vec<_>>(),
            )?)));
        }
        _ => (),
    }
    Ok(None)
}

fn run() -> Result<ExitCode, Box<dyn Error>> {
    let mut args = env::args().skip(1);
    let (Some(policy), Some(root)) = (args.next(), args.next()) else {
        return Err("usage: ci-policy concurrency|sccache ROOT [STRICT_REF]".into());
    };
    let root = Path::new(&root);
    let canonical_root = root.canonicalize()?;
    let root = canonical_root.as_path();
    if let Some(code) = native_command(&policy, root, &mut args)? {
        return Ok(code);
    }
    if dispatch_stdin_policy(&policy)? {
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
    let paths: Vec<PathBuf> = args.map(PathBuf::from).collect();
    let paths = if paths.is_empty() {
        workspace::workflow_paths(root)?
    } else {
        paths
    };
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
