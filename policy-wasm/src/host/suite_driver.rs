//! Execute only guest-validated suites. All process and runner I/O is native.
use super::{Policy, Result, checked};
use crate::suite_types::{PlainScope, StrictScope};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

fn setting(name: &str) -> Result<String> {
    Ok(env::var(name)?)
}

fn output(name: &str, value: &str) -> Result<()> {
    if value.contains(['\r', '\n']) {
        return Err("Multiline runner output rejected".into());
    }
    writeln!(
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(setting("GITHUB_OUTPUT")?)?,
        "{name}={value}"
    )?;
    Ok(())
}

fn within(root: &Path, path: &Path) -> Result<PathBuf> {
    let path = path.canonicalize()?;
    if !path.starts_with(root) {
        return Err("Workspace escapes caller checkout".into());
    }
    Ok(path)
}

fn relative(root: &Path, path: &Path) -> Result<String> {
    let rel = path
        .strip_prefix(root)?
        .to_str()
        .ok_or("Non-UTF8 workspace")?;
    Ok(if rel.is_empty() {
        ".".into()
    } else {
        rel.into()
    })
}

fn workspaces(
    root: &Path,
    scopes: &[StrictScope],
    toolchain: &str,
) -> Result<BTreeMap<String, String>> {
    let mut resolved = BTreeMap::new();
    for scope in scopes {
        if resolved.contains_key(&scope.directory) {
            continue;
        }
        let cwd = within(root, &root.join(&scope.directory))?;
        let manifest = checked(
            "cargo locate-project",
            Command::new("cargo")
                .args([
                    &format!("+{toolchain}"),
                    "locate-project",
                    "--workspace",
                    "--message-format",
                    "plain",
                ])
                .current_dir(cwd)
                .output()?,
        )?;
        let path = within(root, Path::new(manifest.trim()))?;
        let directory = relative(root, path.parent().ok_or("Missing workspace directory")?)?;
        resolved.insert(scope.directory.clone(), directory);
    }
    Ok(resolved)
}

fn workspace_for<'a>(
    workspaces: &'a BTreeMap<String, String>,
    scope: &StrictScope,
) -> Result<&'a str> {
    Ok(workspaces
        .get(&scope.directory)
        .ok_or("Missing resolved workspace")?)
}

fn dependency_directories(
    scopes: &[StrictScope],
    workspaces: &BTreeMap<String, String>,
) -> Result<Vec<String>> {
    let mut seen = BTreeSet::new();
    let mut dirs = Vec::new();
    for scope in scopes.iter().filter(|scope| scope.dependency_quality) {
        let dir = workspace_for(workspaces, scope)?;
        if seen.insert(dir) {
            dirs.push(dir.to_owned());
        }
    }
    Ok(dirs)
}

fn phase(
    root: &Path,
    gate: &Path,
    scope: &StrictScope,
    directory: &str,
    toolchain: &str,
    phase: &str,
    plan: Option<&Path>,
) -> Result<()> {
    let mut child = Command::new("bash");
    child
        .arg(gate.join("scripts/strict_clippy.sh"))
        .args(["--toolchain", toolchain, "--phase", phase])
        .current_dir(root)
        .env("GITHUB_WORKSPACE", root)
        .env(
            "RUST_SKILLS2_ACTION_DIR",
            gate.join(".github/actions/rust-strict"),
        )
        .env("RUST_SKILLS2_WORKING_DIRECTORY", directory)
        .env("RUST_SKILLS2_CARGO_ARGS", scope.cargo.join(" "))
        .env("RUST_SKILLS2_ALLOW_TEST_PANICS", scope.panics.to_string());
    if let Some(plan) = plan {
        child.arg("--plan").arg(plan);
    }
    println!("Strict Rust {phase}: {}", scope.name);
    let status = child.status()?;
    if !status.success() {
        return Err(format!("Strict Rust {phase} failed: {}: {status}", scope.name).into());
    }
    Ok(())
}

struct PlanDirectory {
    path: PathBuf,
    remove: bool,
}
impl Drop for PlanDirectory {
    fn drop(&mut self) {
        if self.remove
            && let Err(error) = fs::remove_dir_all(&self.path)
        {
            eprintln!("Cannot remove strict plan directory: {error}");
        }
    }
}

fn temp_root() -> Result<PathBuf> {
    Ok(PathBuf::from(setting("RUNNER_TEMP")?).canonicalize()?)
}

fn create_plan() -> Result<PlanDirectory> {
    let template = temp_root()?.join("strict-plan.XXXXXXXX");
    let path = checked(
        "mktemp",
        Command::new("mktemp").arg("-d").arg(template).output()?,
    )?;
    Ok(PlanDirectory {
        path: PathBuf::from(path.trim_end()),
        remove: true,
    })
}

fn existing_plan() -> Result<PlanDirectory> {
    let path = PathBuf::from(setting("STRICT_PLAN_DIR")?).canonicalize()?;
    if path.parent() != Some(temp_root()?.as_path())
        || !path
            .file_name()
            .and_then(|v| v.to_str())
            .is_some_and(|v| v.starts_with("strict-plan."))
    {
        return Err("Invalid runner-local strict plan directory".into());
    }
    Ok(PlanDirectory { path, remove: true })
}

fn preflight(root: &Path, gate: &Path, scopes: &[StrictScope], toolchain: &str) -> Result<()> {
    let workspaces = workspaces(root, scopes, toolchain)?;
    let mut formatted = BTreeSet::new();
    for scope in scopes {
        let directory = workspace_for(&workspaces, scope)?;
        if formatted.insert(directory) {
            phase(root, gate, scope, directory, toolchain, "format", None)?;
        }
    }
    let mut plan = create_plan()?;
    for scope in scopes {
        phase(
            root,
            gate,
            scope,
            &scope.directory,
            toolchain,
            "preflight",
            Some(&plan.path.join(&scope.name)),
        )?;
    }
    output(
        "plan-dir",
        plan.path.to_str().ok_or("Non-UTF8 plan directory")?,
    )?;
    plan.remove = false;
    Ok(())
}

fn compile(root: &Path, gate: &Path, scopes: &[StrictScope], toolchain: &str) -> Result<()> {
    let plan = existing_plan()?;
    let mut failures = Vec::new();
    for scope in scopes {
        if let Err(error) = phase(
            root,
            gate,
            scope,
            &scope.directory,
            toolchain,
            "compile",
            Some(&plan.path.join(&scope.name)),
        ) {
            failures.push(error.to_string());
            let _ = Command::new("cargo")
                .args([
                    &format!("+{toolchain}"),
                    "report",
                    "future-incompatibilities",
                ])
                .current_dir(root.join(&scope.directory))
                .status();
        }
    }
    if !failures.is_empty() {
        return Err(failures.join("; ").into());
    }
    Ok(())
}

pub fn strict(policy: &Policy, args: &[String]) -> Result<()> {
    let [operation, gate, spec] = args else {
        return Err("usage: ci-host strict-suites PHASE STRICT_POLICY_CHECKOUT SPEC_JSON".into());
    };
    let gate = PathBuf::from(gate).canonicalize()?;
    let spec: Value = serde_json::from_str(spec)?;
    let scopes: Vec<StrictScope> = policy.execute("strict-suite-plan", &spec)?;
    if operation == "prepare" {
        return Ok(());
    }
    let toolchain = setting("STRICT_TOOLCHAIN")?;
    match operation.as_str() {
        "dependency-directories" => output(
            "directories",
            &serde_json::to_string(&dependency_directories(
                &scopes,
                &workspaces(&policy.root, &scopes, &toolchain)?,
            )?)?,
        ),
        "preflight" => preflight(&policy.root, &gate, &scopes, &toolchain),
        "compile" => compile(&policy.root, &gate, &scopes, &toolchain),
        _ => Err("Unknown strict suite phase".into()),
    }
}

fn absolute_setting(name: &str) -> Result<PathBuf> {
    let path = PathBuf::from(setting(name)?);
    if !path.is_absolute() {
        return Err(format!("{name} must be absolute").into());
    }
    Ok(path)
}

pub fn plain(policy: &Policy, args: &[String]) -> Result<()> {
    let [spec] = args else {
        return Err("usage: ci-host plain-suites SPEC_JSON".into());
    };
    if setting("RUSTC_WRAPPER")?.is_empty() {
        return Err("Mandatory managed sccache required".into());
    }
    let target = absolute_setting("CARGO_TARGET_DIR")?;
    let build = match env::var("CARGO_BUILD_BUILD_DIR") {
        Ok(value) if !value.is_empty() => absolute_setting("CARGO_BUILD_BUILD_DIR")?,
        _ => target,
    };
    let spec: Value = serde_json::from_str(spec)?;
    let scopes: Vec<PlainScope> = policy.execute("plain-suite-plan", &spec)?;
    let provider = policy
        .runner
        .parent()
        .and_then(Path::parent)
        .ok_or("Missing provider root")?;
    let runner = provider.join("scripts/run-plain-test-suite.sh");
    let managed = !Path::new("/run/sccache-runtime-session").exists()
        && Command::new("bash")
            .args(["-c", "command -v sccache-runtime >/dev/null"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?
            .success();
    let mut failures = Vec::new();
    for scope in scopes {
        let cwd = within(&policy.root, &policy.root.join(&scope.directory))?;
        println!("Native full test scope: {}", scope.name);
        let mut command = if managed {
            let mut command = Command::new("sccache-runtime");
            command.arg("--project-dir").arg(&cwd).args([
                "--host-toolchain",
                "--leased-intermediates",
                "--",
                "bash",
            ]);
            command
        } else {
            Command::new("bash")
        };
        let status = command
            .arg(&runner)
            .arg(&scope.ignored)
            .arg(scope.doctests.len().to_string())
            .args(&scope.doctests)
            .args(&scope.cargo)
            .current_dir(cwd)
            .env("CARGO_BUILD_BUILD_DIR", &build)
            .status();
        match status {
            Ok(status) if status.success() => (),
            Ok(status) => failures.push(format!("{}: {status}", scope.name)),
            Err(error) => failures.push(format!("{}: {error}", scope.name)),
        }
    }
    if !failures.is_empty() {
        return Err(failures.join("; ").into());
    }
    Ok(())
}
