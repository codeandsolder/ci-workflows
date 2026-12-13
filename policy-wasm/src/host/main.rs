//! Native Git/GitHub transport for portable CI policy. This binary executes
//! Git operations that WASI cannot perform and delegates policy to Wasmer.
use ci_policy::calendar;
mod ci_plan;
mod dependency_scan;
mod fleet_dependency;
mod fleet_scope;
mod git_read;
mod git_validation;
mod github;
mod health;
mod impact_archive;
mod impact_driver;
#[path = "../impact_types.rs"]
mod impact_types;
mod language_quality;
mod native_automerge;
mod package_scope;
mod provider_pin;
mod quarantine;
mod quarantine_http;
mod quarantine_snapshot;
mod reference_glob;
mod renovate_recheck;
mod runner_admission;
mod runner_io;
mod stable_review;
mod strict_pin;
mod suite_driver;
#[path = "../suite_types.rs"]
mod suite_types;
#[cfg(test)]
#[path = "../../tests/native/fixture.rs"]
mod test_fixture;
mod tracker;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::{
    env,
    error::Error,
    ffi::OsStr,
    io::Write,
    path::PathBuf,
    process::{Command, ExitCode, Output, Stdio},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn command<I, S>(program: &str, args: I, input: Option<&[u8]>) -> Result<Output>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut child = Command::new(program)
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(input) = input {
        child
            .stdin
            .take()
            .ok_or("Missing command stdin")?
            .write_all(input)?;
    }
    Ok(child.wait_with_output()?)
}

fn checked(program: &str, output: Output) -> Result<String> {
    if !output.status.success() {
        return Err(format!(
            "{program} failed ({}): {}{}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
        .into());
    }
    Ok(String::from_utf8(output.stdout)?)
}

struct Policy {
    runner: PathBuf,
    module: PathBuf,
    root: PathBuf,
}
impl Policy {
    fn execute<T: DeserializeOwned>(&self, mode: &str, input: &Value) -> Result<T> {
        let output = command(
            "bash",
            [
                self.runner.as_os_str(),
                self.module.as_os_str(),
                OsStr::new(mode),
                self.root.as_os_str(),
            ],
            Some(&serde_json::to_vec(input)?),
        )?;
        let result = checked("Wasmer policy", output)?;
        Ok(serde_json::from_str(&result)?)
    }
}

fn run() -> Result<ExitCode> {
    let args: Vec<_> = env::args().skip(1).collect();
    let [runner, module, operation, rest @ ..] = args.as_slice() else {
        return Err("usage: ci-host RUNNER MODULE OPERATION ARGS...".into());
    };
    let policy = Policy {
        runner: PathBuf::from(runner).canonicalize()?,
        module: PathBuf::from(module).canonicalize()?,
        root: env::current_dir()?.canonicalize()?,
    };
    match operation.as_str() {
        "reference-glob" => reference_glob::run(&policy.root, rest)?,
        "strict-policy-pin" => strict_pin::run(&policy, rest)?,
        "fleet-dependency-report" => fleet_dependency::run(&policy, rest)?,
        "native-automerge" => native_automerge::run(&policy, rest)?,
        "renovate-recheck" => return Ok(ExitCode::from(renovate_recheck::run(&policy, rest)?)),
        "runner-availability" => return Ok(ExitCode::from(runner_admission::run(&policy, rest)?)),
        "quarantine" => return Ok(ExitCode::from(quarantine::run(&policy, rest)?)),
        "verify-provider" if rest.is_empty() => provider_pin::run(&policy)?,
        "impact" => impact_driver::run(&policy, rest)?,
        "dependency-scan" => dependency_scan::run(&policy, rest)?,
        "stable-release-review" => stable_review::run(&policy, rest)?,
        "strict-suites" => suite_driver::strict(&policy, rest)?,
        "plain-suites" => suite_driver::plain(&policy, rest)?,
        "ci-plan" => ci_plan::run(&policy, rest)?,
        "health" => health::run(&policy, rest)?,
        "cargo-package-scope" => package_scope::run(&policy.root, rest)?,
        "provider-scope" if rest.is_empty() => git_validation::provider_scope(&policy.root)?,
        "changed-validation" => {
            let root = checked(
                "git",
                command("git", ["rev-parse", "--show-toplevel"], None)?,
            )?;
            let result =
                git_validation::changed_validation(std::path::Path::new(root.trim_end()), rest);
            return match result {
                Ok(code) => Ok(ExitCode::from(code)),
                Err(error) => {
                    eprintln!("ci-host: {error}");
                    Ok(ExitCode::from(2))
                }
            };
        }
        "detect-languages" => language_quality::detect_cli(&policy.root, rest)?,
        "run-quality" => {
            return Ok(ExitCode::from(language_quality::run_cli(
                &policy.root,
                rest,
            )?));
        }
        _ => tracker::run(&policy, operation, rest)?,
    }
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(error) => {
            eprintln!("ci-host: {error}");
            ExitCode::FAILURE
        }
    }
}
