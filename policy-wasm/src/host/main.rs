//! Native Git/GitHub transport for portable CI policy. This binary executes
//! Git operations that WASI cannot perform and delegates policy to Wasmer.
mod health;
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

fn run() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    let [runner, module, operation, rest @ ..] = args.as_slice() else {
        return Err("usage: ci-host RUNNER MODULE OPERATION ARGS...".into());
    };
    let policy = Policy {
        runner: PathBuf::from(runner).canonicalize()?,
        module: PathBuf::from(module).canonicalize()?,
        root: env::current_dir()?.canonicalize()?,
    };
    if operation == "health" {
        health::run(&policy, rest)
    } else {
        tracker::run(&policy, operation, rest)
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ci-host: {error}");
            ExitCode::FAILURE
        }
    }
}
