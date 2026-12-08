//! Native scanner processes and artifact transport. WASI owns selection,
//! report interpretation and the mandatory consolidation decision.
use super::{Policy, Result, checked};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{self, Write},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const PREFIX: &str = "rust-dependency-scan-";
const WORKSPACE_BUDGET: u64 = 430;

#[derive(Default, Serialize)]
struct Scan {
    stdout: String,
    stderr: String,
    status: Option<i32>,
    error: Option<String>,
}

fn scan(binary: &str, args: &[&str], cwd: &Path, seconds: u64) -> Scan {
    // All scanner descendants stay in the worker's process group, so a
    // cancelled workflow stops both the worker and any running scan.
    match Command::new("timeout")
        .args([
            "--foreground",
            "--kill-after=5",
            &seconds.to_string(),
            binary,
        ])
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .output()
    {
        Ok(output) => Scan {
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            status: output.status.code(),
            error: None,
        },
        Err(error) => Scan {
            error: Some(error.to_string()),
            ..Scan::default()
        },
    }
}

fn append(path: &Path, text: &str) -> Result<()> {
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(text.as_bytes())?;
    Ok(())
}
fn output(name: &str, value: &str) -> Result<()> {
    if value.contains(['\n', '\r']) {
        return Err("Invalid output value".into());
    }
    append(
        Path::new(&env::var("GITHUB_OUTPUT")?),
        &format!("{name}={value}\n"),
    )
}
fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let mut file = fs::File::create(path)?;
    serde_json::to_writer_pretty(&mut file, value)?;
    writeln!(file)?;
    Ok(())
}
fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}

struct Selection {
    directories: Vec<String>,
    installed: bool,
    anoint: Option<String>,
}
impl Selection {
    fn new(policy: &Policy) -> Result<Self> {
        let input: Value = serde_json::from_str(&env::var("DEPENDENCY_DIRECTORIES")?)?;
        Ok(Self {
            directories: policy.execute("dependency-directories", &input)?,
            installed: env::var("DEPENDENCY_SCANNERS_INSTALLED").as_deref() == Ok("success"),
            anoint: env::var("DEPENDENCY_ANOINT_BINARY")
                .ok()
                .filter(|v| !v.is_empty()),
        })
    }
}

fn failure_detail(scan: Option<&Scan>, present: bool, installed: bool) -> String {
    if !present {
        return "selected workspace does not contain Cargo.toml".into();
    }
    if !installed {
        return "verified cargo-anoint binary was not supplied".into();
    }
    let Some(scan) = scan else {
        return "cargo-anoint was not executed".into();
    };
    let mut details = Vec::new();
    if let Some(error) = &scan.error {
        details.push(error.clone());
    }
    details.push(format!(
        "exit {}",
        scan.status
            .map_or_else(|| "unavailable".into(), |v| v.to_string())
    ));
    let diagnostic = scan.stderr.trim();
    if !diagnostic.is_empty() {
        let mut tail: Vec<_> = diagnostic.chars().rev().take(4096).collect();
        tail.reverse();
        let mut text = tail.into_iter().collect::<String>();
        if text.len() < diagnostic.len() {
            text.insert_str(0, "[stderr truncated to final 4096 characters] ");
        }
        details.push(text);
    } else if scan.status == Some(0) {
        details.push("scanner returned an invalid workspace JSON report".into());
    }
    details.join("; ")
}

struct Scans {
    audit: Option<Scan>,
    unused: Option<Scan>,
    anoint: Option<Scan>,
}

fn execute_scanners(
    selection: &Selection,
    present: bool,
    cwd: &Path,
    manifest: &Path,
    config: &Path,
) -> Scans {
    let audit = (present && selection.installed).then(|| {
        scan(
            "cargo-deny",
            &[
                "-f",
                "json",
                "--config",
                &config.to_string_lossy(),
                "--manifest-path",
                &manifest.to_string_lossy(),
                "--workspace",
                "check",
                "advisories",
            ],
            cwd,
            120,
        )
    });
    let unused = (present && selection.installed).then(|| {
        let mut args = vec!["--with-metadata", "--json", "--skip-target-dir"];
        for name in [
            ".ci-workflows",
            ".rust-skills2-gate",
            "node_modules",
            ".git",
        ] {
            if cwd.join(name).exists() {
                args.extend(["--skip-patterns", name]);
            }
        }
        scan("cargo-machete", &args, cwd, 120)
    });
    let anoint = selection
        .anoint
        .as_deref()
        .filter(|_| present)
        .map(|binary| {
            scan(
                binary,
                &[
                    "anoint",
                    "--workspace",
                    "--no-intel",
                    "--no-advisories",
                    "--json",
                    "--all-features",
                    "--all-targets",
                    "--fail-on-overlap",
                ],
                cwd,
                180,
            )
        });
    Scans {
        audit,
        unused,
        anoint,
    }
}

fn scan_workspace(
    policy: &Policy,
    selection: &Selection,
    directory: &str,
    report: &Path,
    summary: Option<&Path>,
) -> Result<()> {
    let cwd = policy.root.join(directory).canonicalize()?;
    if !cwd.starts_with(&policy.root) {
        return Err("Workspace escapes caller checkout".into());
    }
    fs::create_dir_all(report)?;
    let manifest = cwd.join("Cargo.toml");
    let present = manifest.is_file();
    let provider = policy
        .runner
        .parent()
        .and_then(Path::parent)
        .ok_or("Missing provider root")?;
    let config = provider.join(".github/actions/rust-dependency-quality/deny.toml");
    let Scans {
        audit,
        unused,
        anoint,
    } = execute_scanners(selection, present, &cwd, &manifest, &config);
    fs::write(
        report.join("audit.jsonl"),
        audit.as_ref().map_or_else(
            || "Scanner unavailable\n".into(),
            |s| format!("{}\n{}", s.stdout, s.stderr),
        ),
    )?;
    fs::write(
        report.join("unused.json"),
        unused.as_ref().map_or("{}", |s| s.stdout.as_str()),
    )?;
    fs::write(
        report.join("anoint.json"),
        anoint.as_ref().map_or("{}", |s| s.stdout.as_str()),
    )?;
    let parsed: Value = policy.execute(
        "dependency-report",
        &json!({"audit":audit,"unused":unused,"anoint":anoint}),
    )?;
    write_json(
        &report.join("results.json"),
        &json!({
            "directory":directory,"audit":parsed["audit"],"unused":parsed["unused"],"anoint":parsed["anoint"],
            "installed":selection.installed,"present":present,"anointInstalled":selection.anoint.is_some(),
            "anointExitCode":anoint.as_ref().and_then(|s|s.status),"anointError":anoint.as_ref().and_then(|s|s.error.as_ref()),
            "anointStderr":anoint.as_ref().map(|s|&s.stderr),
            "auditExitCode":audit.as_ref().and_then(|s|s.status),"auditError":audit.as_ref().and_then(|s|s.error.as_ref()),
            "unusedExitCode":unused.as_ref().and_then(|s|s.status),"unusedError":unused.as_ref().and_then(|s|s.error.as_ref()),
            "unusedStderr":unused.as_ref().map(|s|&s.stderr)
        }),
    )?;
    let body = if present {
        parsed["summary"]
            .as_str()
            .ok_or("Missing dependency summary")?
    } else {
        "## Rust dependency health\n\nGate failed: selected directory does not contain Cargo.toml.\n"
    };
    let text = format!("Workspace: `{}`\n\n{body}", directory.replace('`', "&#96;"));
    if let Some(path) = summary {
        append(path, &text)?;
    } else {
        print!("{text}");
    }
    if let Some(failure) = parsed["failure"].as_str() {
        let detail = if parsed["anoint"]["failed"] == true {
            format!(
                ": {}",
                failure_detail(anoint.as_ref(), present, selection.anoint.is_some())
            )
        } else {
            String::new()
        };
        return Err(format!("{failure}{detail}").into());
    }
    Ok(())
}

#[derive(Serialize)]
struct Index<'a> {
    directory: &'a str,
    report: String,
}

fn scan_workspaces(
    policy: &Policy,
    selection: &Selection,
    root: &Path,
    summary: Option<&Path>,
) -> Result<()> {
    fs::create_dir_all(root)?;
    let entries: Vec<_> = selection
        .directories
        .iter()
        .enumerate()
        .map(|(index, directory)| Index {
            directory,
            report: format!("workspace-{index}"),
        })
        .collect();
    write_json(&root.join("index.json"), &entries)?;
    let mut failures = Vec::new();
    for entry in entries {
        if let Err(error) = scan_workspace(
            policy,
            selection,
            entry.directory,
            &root.join(entry.report),
            summary,
        ) {
            failures.push(format!("{}: {error}", entry.directory));
        }
    }
    if !failures.is_empty() {
        return Err(format!("Dependency gate failed: {}", failures.join("; ")).into());
    }
    Ok(())
}

#[derive(Deserialize, Serialize)]
struct Worker {
    pid: u32,
    deadline: u64,
    executable: PathBuf,
}
#[derive(Deserialize, Serialize)]
struct Status {
    status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}
fn temp() -> Result<PathBuf> {
    Ok(PathBuf::from(env::var("RUNNER_TEMP")?).canonicalize()?)
}
fn state(path: &str) -> Result<PathBuf> {
    let path = PathBuf::from(path).canonicalize()?;
    if path.parent() != Some(temp()?.as_path())
        || !path
            .file_name()
            .and_then(|v| v.to_str())
            .is_some_and(|v| v.starts_with(PREFIX))
    {
        return Err("Invalid runner-local dependency scan state".into());
    }
    Ok(path)
}

fn owned(worker: &Worker, directory: &Path) -> Result<bool> {
    if worker.pid <= 1 {
        return Ok(false);
    }
    let cmdline = match fs::read(format!("/proc/{}/cmdline", worker.pid)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    let args: Vec<_> = cmdline
        .strip_suffix(&[0])
        .unwrap_or(&cmdline)
        .split(|byte| *byte == 0)
        .collect();
    Ok(args.len() == 6
        && args[0] == worker.executable.as_os_str().as_encoded_bytes()
        && args[3] == b"dependency-scan"
        && args[4] == b"worker"
        && args[5] == directory.as_os_str().as_encoded_bytes())
}

fn stop(worker: &Worker, directory: &Path) -> Result<()> {
    for signal in ["-TERM", "-KILL"] {
        if !owned(worker, directory)? {
            return Ok(());
        }
        let status = Command::new("kill")
            .args([signal, "--", &format!("-{}", worker.pid)])
            .status()?;
        if !status.success() && owned(worker, directory)? {
            return Err("Cannot stop owned dependency scan process group".into());
        }
        for _ in 0..10 {
            if !owned(worker, directory)? {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(50));
        }
    }
    Ok(())
}

fn start(policy: &Policy) -> Result<()> {
    let selection = Selection::new(policy)?;
    let template = temp()?.join(format!("{PREFIX}XXXXXXXX"));
    let path = checked(
        "mktemp",
        Command::new("mktemp").arg("-d").arg(template).output()?,
    )?;
    let directory = PathBuf::from(path.trim_end());
    let result = (|| -> Result<()> {
        write_json(&directory.join("selection.json"), &selection.directories)?;
        let log = fs::File::create(directory.join("worker.log"))?;
        let executable = env::current_exe()?;
        let deadline = now()? + u64::try_from(selection.directories.len())? * WORKSPACE_BUDGET + 10;
        let child = Command::new(&executable)
            .arg(&policy.runner)
            .arg(&policy.module)
            .args(["dependency-scan", "worker"])
            .arg(&directory)
            .current_dir(&policy.root)
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::from(log.try_clone()?))
            .stderr(Stdio::from(log))
            .spawn()?;
        let worker = Worker {
            pid: child.id(),
            deadline,
            executable,
        };
        let result = write_json(&directory.join("worker.json"), &worker).and_then(|()| {
            output(
                "scan-state",
                directory.to_str().ok_or("Non-UTF8 state path")?,
            )
        });
        if result.is_err() {
            stop(&worker, &directory)?;
        }
        result
    })();
    if result.is_err() {
        fs::remove_dir_all(&directory)?;
    }
    result
}

fn worker(policy: &Policy, directory: &Path) -> Result<()> {
    let mut selection = Selection::new(policy)?;
    selection.directories = read_json(&directory.join("selection.json"))?;
    let status = match scan_workspaces(
        policy,
        &selection,
        &directory.join("report"),
        Some(&directory.join("summary.md")),
    ) {
        Ok(()) => Status {
            status: "success".into(),
            reason: None,
        },
        Err(error) => Status {
            status: "failed".into(),
            reason: Some(error.to_string()),
        },
    };
    write_json(&directory.join("status.tmp"), &status)?;
    fs::rename(directory.join("status.tmp"), directory.join("status.json"))?;
    if let Some(reason) = status.reason {
        return Err(reason.into());
    }
    Ok(())
}

fn finish(directory: &Path, publish: bool) -> Result<()> {
    let worker: Worker = read_json(&directory.join("worker.json"))?;
    if !publish {
        stop(&worker, directory)?;
        fs::remove_dir_all(directory)?;
        return Ok(());
    }
    let marker = directory.join("status.json");
    while !marker.exists() && owned(&worker, directory)? && now()? < worker.deadline {
        thread::sleep(Duration::from_millis(100));
    }
    let status: Status = if marker.exists() {
        read_json(&marker)?
    } else {
        stop(&worker, directory)?;
        Status{status:"unavailable".into(),reason:Some("Dependency scanner exited without a result or exceeded its existing tool time budget".into())}
    };
    let report = directory.join("report");
    fs::create_dir_all(&report)?;
    write_json(&report.join("run-status.json"), &status)?;
    io::stdout().write_all(&fs::read(directory.join("worker.log"))?)?;
    if let Ok(path) = env::var("GITHUB_STEP_SUMMARY") {
        let path = Path::new(&path);
        if directory.join("summary.md").exists() {
            append(path, &fs::read_to_string(directory.join("summary.md"))?)?;
        }
        if let Some(reason) = &status.reason {
            append(
                path,
                &format!("\nDependency gate failed or incomplete: {reason}\n"),
            )?;
        }
    }
    output(
        "report-root",
        report.to_str().ok_or("Non-UTF8 report path")?,
    )?;
    if status.status != "success" {
        return Err(status
            .reason
            .unwrap_or_else(|| "Dependency gate failed or incomplete".into())
            .into());
    }
    Ok(())
}

pub fn run(policy: &Policy, args: &[String]) -> Result<()> {
    match args {
        [operation] if operation=="validate"=>{Selection::new(policy)?;Ok(())}
        [operation] if operation=="run"=>{
            let summary=env::var_os("GITHUB_STEP_SUMMARY").map(PathBuf::from);
            scan_workspaces(policy,&Selection::new(policy)?,&temp()?.join("rust-dependency-quality"),summary.as_deref())
        }
        [operation] if operation=="start"=>start(policy),
        [operation,path] if operation=="worker"=>worker(policy,&state(path)?),
        [operation,path,publish] if operation=="finish"&&matches!(publish.as_str(),"true"|"false")=>finish(&state(path)?,publish=="true"),
        _=>Err("usage: ci-host dependency-scan validate|run|start|worker STATE|finish STATE true|false".into()),
    }
}
