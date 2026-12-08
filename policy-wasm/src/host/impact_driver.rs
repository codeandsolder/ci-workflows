//! Execute each named Rust test scope once. Preserve coverage baselines,
//! verified shard archives, timing history, and authoritative exit status.
use super::{
    Policy, Result, checked,
    impact_archive::{Context, Phase},
    runner_io::{
        append, digest, output, path_text, read_json, remove, scratch, setting_path, summary,
        write_json,
    },
};
use crate::impact_types::{Suite, Timing};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

struct Tools {
    repository: String,
    revision: String,
    nextest: String,
    installer: PathBuf,
}
impl Tools {
    fn load(policy: &Policy) -> Result<Self> {
        let root = policy
            .runner
            .parent()
            .and_then(Path::parent)
            .ok_or("Missing provider root")?;
        let recipe = root.join("languages/tools/build.sh");
        let info = |name: &str| {
            checked(
                "tool recipe",
                Command::new("bash")
                    .arg(&recipe)
                    .args(["--info", name])
                    .output()?,
            )
        };
        let collector = info("cargo-affected")?;
        let fields: Vec<_> = collector.trim().split('\t').collect();
        let [repository, _, revision] = fields.as_slice() else {
            return Err("Invalid collector source identity".into());
        };
        let nextest = info("cargo-nextest")?;
        let version = nextest
            .trim()
            .split('\t')
            .nth(1)
            .and_then(|v| v.strip_prefix("cargo-nextest-"))
            .ok_or("Invalid Nextest source identity")?;
        Ok(Self {
            repository: (*repository).into(),
            revision: (*revision).into(),
            nextest: version.into(),
            installer: root.join("languages/tools/install.sh"),
        })
    }
    fn install(&self, ctx: &Context, local: Option<&str>) -> Result<()> {
        let path = if matches!(ctx.phase, Phase::Shard | Phase::Merge) {
            ctx.install_archived()?
        } else {
            let root = if let Some(root) = local {
                Path::new(root).join(&self.revision)
            } else {
                setting_path("RUNNER_TEMP")?.join("cargo-affected-install")
            };
            let binary = checked(
                "collector install",
                Command::new("bash")
                    .arg(&self.installer)
                    .arg("cargo-affected")
                    .arg(root.join("bin"))
                    .output()?,
            )?;
            let binary = Path::new(binary.trim());
            if !binary.is_file() {
                return Err("Collector installer did not return an executable".into());
            }
            binary
                .parent()
                .ok_or("Missing collector installation directory")?
                .to_owned()
        };
        append(
            Path::new(&env::var("GITHUB_PATH")?),
            &format!("{}\n", path_text(&path)?),
        )
    }
}
fn checked_at(program: &str, args: &[&str], cwd: &Path) -> Result<String> {
    Ok(checked(
        program,
        Command::new(program).args(args).current_dir(cwd).output()?,
    )?
    .trim()
    .to_owned())
}
fn cwd(policy: &Policy, suite: &Suite) -> Result<PathBuf> {
    let cwd = policy.root.join(&suite.directory).canonicalize()?;
    if !cwd.starts_with(&policy.root) {
        return Err("Test suite escapes caller repository".into());
    }
    let manifest = checked_at(
        "cargo",
        &["locate-project", "--workspace", "--message-format", "plain"],
        &cwd,
    )?;
    if Path::new(&manifest)
        .parent()
        .ok_or("Missing workspace directory")?
        .canonicalize()?
        != cwd
    {
        return Err("test-suite directory must be the Cargo workspace root".into());
    }
    Ok(cwd)
}

#[derive(Deserialize, Serialize)]
struct Entry {
    suite: Suite,
    cwd: PathBuf,
    state_dir: PathBuf,
    impact_dir: PathBuf,
    coverage_dir: PathBuf,
    baseline: PathBuf,
    timing: PathBuf,
}
#[derive(Deserialize, Serialize)]
struct Plan {
    entries: Vec<Entry>,
    baseline_dir: PathBuf,
    context: Context,
}
struct Scope {
    suite: Suite,
    cwd: PathBuf,
    workspace: String,
    version: String,
}
impl Scope {
    fn new(policy: &Policy, suite: Suite) -> Result<Self> {
        let cwd = cwd(policy, &suite)?;
        let workspace = path_text(cwd.strip_prefix(&policy.root)?)?.to_owned();
        let version = checked_at("rustc", &["-vV"], &cwd)?;
        Ok(Self {
            suite,
            cwd,
            workspace,
            version,
        })
    }
}
fn target() -> Result<PathBuf> {
    setting_path("CARGO_TARGET_DIR")
}
fn environment() -> Vec<String> {
    ["RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "CARGO_BUILD_TARGET"]
        .iter()
        .map(|key| env::var(key).unwrap_or_default())
        .collect()
}
fn sort_json(rows: &mut [Value]) {
    rows.sort_by_cached_key(Value::to_string);
}
struct Cache {
    baseline_dir: PathBuf,
    group: String,
    timing_dir: PathBuf,
    timing_group: String,
    identity: Value,
}
impl Cache {
    fn new(scopes: &[Scope], tools: &Tools, local: Option<&str>) -> Result<Self> {
        let flags = environment();
        let identity = json!([
            tools.repository,
            tools.revision,
            tools.nextest,
            "linux",
            "x64",
            flags[0],
            flags[1],
            flags[2]
        ]);
        let mut group_rows: Vec<_> = scopes
            .iter()
            .map(|s| json!([s.suite.name, s.workspace, s.version]))
            .collect();
        // Keep the prior logical cache namespace: build identity is
        // separate from coverage DB and duration history identity.
        sort_json(&mut group_rows);
        let group = digest(&json!([identity, group_rows]))?;
        let target = target()?;
        let baseline_dir = local
            .map_or_else(|| target.join("test-impact-baselines"), PathBuf::from)
            .join(&group);
        let mut timing_rows: Vec<_> = scopes
            .iter()
            .map(|s| {
                json!([
                    s.workspace,
                    s.suite.name,
                    s.suite.cargo,
                    s.suite.nextest,
                    s.suite.continuous
                ])
            })
            .collect();
        sort_json(&mut timing_rows);
        let timing_group = digest(&json!([
            [
                "linux",
                "x64",
                env::var("ImageOS").unwrap_or_default(),
                tools.nextest,
                flags[0],
                flags[1],
                flags[2]
            ],
            timing_rows
        ]))?;
        let timing_dir = target.join("test-impact-timings").join(&timing_group);
        fs::create_dir_all(&baseline_dir)?;
        fs::create_dir_all(&timing_dir)?;
        Ok(Self {
            baseline_dir,
            group,
            timing_dir,
            timing_group,
            identity,
        })
    }
    fn entry(&self, scope: Scope, impact: &Path, coverage: &Path) -> Result<Entry> {
        let Scope {
            suite,
            cwd,
            workspace,
            version,
        } = scope;
        let hash = digest(&json!([
            self.identity,
            version,
            workspace,
            suite.name,
            suite.cargo,
            suite.nextest,
            suite.continuous,
            suite.coverage_workspace_root,
            suite.affected
        ]))?;
        let state_dir = target()?
            .join("test-impact-state")
            .join(digest(&json!([workspace, suite.name]))?);
        let impact_dir = impact.join(&suite.name);
        let coverage_dir = coverage.join(&suite.name);
        fs::create_dir(&impact_dir)?;
        if suite.coverage {
            fs::create_dir(&coverage_dir)?;
        }
        let timing = self.timing_dir.join(format!("{}.json", suite.name));
        Ok(Entry {
            suite,
            cwd,
            state_dir,
            impact_dir,
            coverage_dir,
            baseline: self.baseline_dir.join(format!("{hash}.db")),
            timing,
        })
    }
}
fn prepare(policy: &Policy, tools: &Tools, ctx: Context, local: Option<&str>) -> Result<()> {
    let source = if let Some(manifest) = &ctx.manifest {
        serde_json::to_value(&manifest.suites)?
    } else {
        serde_json::from_str(&env::var("TEST_SUITES")?)?
    };
    let suites: Vec<Suite> = policy.execute("impact-suites", &source)?;
    if ctx.phase != Phase::Full && suites.iter().any(|suite| suite.affected) {
        return Err("Affected selection is only supported for ordinary test execution".into());
    }
    let scopes = suites
        .into_iter()
        .map(|suite| Scope::new(policy, suite))
        .collect::<Result<Vec<_>>>()?;
    let cache = Cache::new(&scopes, tools, local)?;
    let dir = scratch("rust-test-suite-")?;
    let result = (|| -> Result<()> {
        let impact = dir.join("impact");
        let coverage = dir.join("coverage");
        fs::create_dir(&impact)?;
        fs::create_dir(&coverage)?;
        let entries = scopes
            .into_iter()
            .map(|scope| cache.entry(scope, &impact, &coverage))
            .collect::<Result<Vec<_>>>()?;
        let has_coverage = matches!(ctx.phase, Phase::Full | Phase::Merge)
            && entries.iter().any(|entry| entry.suite.coverage);
        let plan = dir.join("plan.json");
        write_json(
            &plan,
            &Plan {
                entries,
                baseline_dir: cache.baseline_dir.clone(),
                context: ctx,
            },
        )?;
        for (key, value) in [
            ("prefix", format!("rust-test-impact-v3-{}-", cache.group)),
            ("baseline-dir", path_text(&cache.baseline_dir)?.into()),
            ("timing-dir", path_text(&cache.timing_dir)?.into()),
            (
                "timing-prefix",
                format!("rust-test-timings-v1-{}-", cache.timing_group),
            ),
            ("plan", path_text(&plan)?.into()),
            ("impact-dir", path_text(&impact)?.into()),
            ("coverage-dir", path_text(&coverage)?.into()),
            (
                "artifact-suffix",
                dir.file_name()
                    .and_then(|v| v.to_str())
                    .and_then(|v| v.strip_prefix("rust-test-suite-"))
                    .ok_or("Invalid plan directory")?
                    .into(),
            ),
            ("coverage", has_coverage.to_string()),
        ] {
            output(key, &value)?;
        }
        Ok(())
    })();
    if result.is_err() {
        remove(&dir)?;
    }
    result
}

fn plan() -> Result<Plan> {
    let path = setting_path("TEST_SUITE_PLAN")?.canonicalize()?;
    let temp = setting_path("RUNNER_TEMP")?.canonicalize()?;
    let parent = path.parent().ok_or("Missing plan directory")?;
    if path.file_name().and_then(|v| v.to_str()) != Some("plan.json")
        || parent.parent() != Some(temp.as_path())
        || !parent
            .file_name()
            .and_then(|v| v.to_str())
            .is_some_and(|v| v.starts_with("rust-test-suite-"))
    {
        return Err("Invalid runner-local test suite plan".into());
    }
    read_json(&path)
}
fn now() -> Result<u64> {
    Ok(u64::try_from(
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis(),
    )?)
}
fn metadata_path(db: &Path) -> PathBuf {
    db.with_extension("db.json")
}
fn use_baseline(policy: &Policy, e: &Entry) -> Result<bool> {
    let receipt: Value = read_json(&metadata_path(&e.baseline)).unwrap_or(Value::Null);
    policy.execute("impact-baseline",&json!({"affected":e.suite.affected,"available":e.baseline.is_file(),"ref_type":env::var("GITHUB_REF_TYPE").unwrap_or_default(),"event":env::var("GITHUB_EVENT_NAME").unwrap_or_default(),"collected_at":receipt["collectedAt"].as_u64(),"now":now()?}))
}

fn warning(name: &str, error: impl std::fmt::Display) {
    eprintln!("warning: {name}: {error}");
}
fn checkout_changes(cwd: &Path) -> Result<String> {
    checked_at(
        "git",
        &["status", "--porcelain=v1", "--untracked-files=all"],
        cwd,
    )
}
fn check_checkout(e: &Entry, phase: &str) -> Result<()> {
    let changes = checkout_changes(&e.cwd)?;
    if !changes.is_empty() {
        return Err(format!("{} {phase} left a dirty checkout:\n{changes}", e.suite.name).into());
    }
    Ok(())
}
fn cargo(cwd: &Path, args: &[String], log: Option<&Path>) -> Result<()> {
    let mut command = Command::new("cargo");
    command.args(args).current_dir(cwd);
    if let Some(log) = log {
        command
            .env("NEXTEST_EXPERIMENTAL_LIBTEST_JSON", "1")
            .stdout(Stdio::from(fs::File::create(log)?));
    }
    let status = command.status()?;
    if !status.success() {
        if let Some(log) = log {
            for line in fs::read_to_string(log)?.lines() {
                if let Ok(event) = serde_json::from_str::<Value>(line)
                    && event["type"] == "test"
                    && matches!(
                        event["event"].as_str(),
                        Some("failed" | "timeout" | "exec-fail")
                    )
                {
                    eprintln!("{event}");
                }
            }
        }
        return Err(format!(
            "Cargo exited with {status}: {}",
            args.iter().take(2).cloned().collect::<Vec<_>>().join(" ")
        )
        .into());
    }
    Ok(())
}

fn arguments(values: &[&str]) -> Vec<String> {
    values.iter().map(|v| (*v).to_owned()).collect()
}
fn path_arg(args: &mut Vec<String>, flag: &str, path: &Path) -> Result<()> {
    args.extend([flag.into(), path_text(path)?.into()]);
    Ok(())
}
fn base_args(e: &Entry, operation: &str, collect_root: bool) -> Result<Vec<String>> {
    let mut args = arguments(&["affected", operation]);
    path_arg(&mut args, "--state-dir", &e.state_dir)?;
    if bool::from(e.suite.continuous) {
        args.push("--continuous".into());
    }
    if collect_root && let Some(root) = &e.suite.coverage_workspace_root {
        args.extend(["--coverage-workspace-root".into(), root.clone()]);
    }
    Ok(args)
}
fn report_args(e: &Entry, args: &mut Vec<String>, coverage: bool) -> Result<()> {
    path_arg(args, "--report-json", &e.impact_dir.join("selection.json"))?;
    args.extend(arguments(&["--report-detail", "full"]));
    if coverage {
        path_arg(
            args,
            "--aggregate-profile",
            &e.impact_dir.join("aggregate.profdata"),
        )?;
        if e.suite.coverage {
            path_arg(args, "--build-info-json", &e.impact_dir.join("build.json"))?;
        }
    }
    Ok(())
}
fn nextest_args(e: &Entry, args: &mut Vec<String>, include_cargo: bool) {
    args.extend(arguments(&[
        "--",
        "--no-fail-fast",
        "--message-format",
        "libtest-json-plus",
    ]));
    if include_cargo {
        args.extend(e.suite.cargo.iter().cloned());
    }
    args.extend(e.suite.nextest.iter().cloned());
}
fn full_args(e: &Entry, selective: bool) -> Result<Vec<String>> {
    let mut args = base_args(e, if selective { "run" } else { "collect" }, !selective)?;
    if selective && e.suite.prune_targets {
        args.push("--prune-targets".into());
    }
    report_args(e, &mut args, !selective && e.suite.coverage)?;
    nextest_args(e, &mut args, true);
    Ok(args)
}
fn doctest(e: &Entry) -> Result<()> {
    if let Some(args) = &e.suite.doctests {
        check_checkout(e, "doctests preflight")?;
        let mut command = arguments(&["test", "--doc"]);
        command.extend(args.iter().cloned());
        cargo(&e.cwd, &command, None)?;
    }
    Ok(())
}
fn prepare_timings(policy: &Policy, e: &Entry, destination: &Path) -> Result<()> {
    let mut records: Vec<Timing> = Vec::new();
    if e.timing.is_file() {
        let cached = (|| -> Result<Vec<Timing>> {
            policy.execute("impact-timings", &read_json(&e.timing)?)
        })();
        match cached {
            Ok(v) => records = v,
            Err(error) => warning(&e.suite.name, error),
        }
    }
    if records.is_empty()
        && let Some(seed) = &e.suite.timing_seed
    {
        let path = e.cwd.join(seed).canonicalize()?;
        if path == e.cwd || !path.starts_with(&e.cwd) {
            return Err("timing-seed escapes its test workspace".into());
        }
        records = policy.execute("impact-timings", &read_json(&path)?)?;
    }
    println!(
        "{}: loaded {} historical test durations",
        e.suite.name,
        records.len()
    );
    write_json(destination, &records)
}
fn archive(policy: &Policy, tools: &Tools, plan: &Plan) -> Result<()> {
    let root = plan.context.archive_root()?;
    fs::create_dir(&root)?;
    for e in &plan.entries {
        check_checkout(e, "archive preflight")?;
        let dir = root.join(&e.suite.name);
        fs::create_dir(&dir)?;
        prepare_timings(policy, e, &dir.join("timings.json"))?;
        let mut args = base_args(e, "archive", true)?;
        path_arg(&mut args, "--output", &dir.join("tests.tar.zst"))?;
        args.push("--".into());
        args.extend(e.suite.cargo.iter().cloned());
        cargo(&e.cwd, &args, None)?;
        doctest(e)?;
        check_checkout(e, "archive")?;
        remove(&e.state_dir)?;
    }
    let suites = plan
        .entries
        .iter()
        .map(|e| e.suite.clone())
        .collect::<Vec<_>>();
    plan.context.publish(
        &suites,
        &tools.revision,
        &setting_path("RUNNER_TEMP")?.join("cargo-affected-install/bin/cargo-affected"),
    )
}
fn shard(plan: &Plan) -> Result<()> {
    let ctx = &plan.context;
    ctx.restore_assets()?;
    let root = ctx.shard_root()?;
    fs::create_dir(&root)?;
    let mut failed = false;
    for e in &plan.entries {
        let dir = root.join(&e.suite.name);
        fs::create_dir(&dir)?;
        let result = (|| -> Result<()> {
            check_checkout(e, "shard preflight")?;
            let archive = ctx.archive_root()?.join(&e.suite.name);
            let mut args = base_args(e, "collect", false)?;
            path_arg(&mut args, "--archive", &archive.join("tests.tar.zst"))?;
            path_arg(&mut args, "--shard-output", &dir.join("bundle"))?;
            args.extend([
                "--weighted-partition".into(),
                format!("{}/{}", ctx.index, ctx.count),
            ]);
            path_arg(&mut args, "--test-timings", &archive.join("timings.json"))?;
            nextest_args(e, &mut args, false);
            cargo(&e.cwd, &args, Some(&dir.join("nextest.jsonl")))?;
            check_checkout(e, "shard")
        })();
        if let Err(error) = result {
            eprintln!("{}: {error}", e.suite.name);
            failed = true;
        }
        remove(&e.state_dir)?;
    }
    if failed {
        return Err("One or more authoritative test scopes failed".into());
    }
    Ok(())
}
fn merge(e: &Entry, ctx: &Context) -> Result<()> {
    let dirs = ctx.shards()?;
    let mut log = fs::File::create(e.impact_dir.join("nextest.jsonl"))?;
    let mut args = base_args(e, "merge-shards", false)?;
    path_arg(
        &mut args,
        "--archive",
        &ctx.archive_root()?
            .join(&e.suite.name)
            .join("tests.tar.zst"),
    )?;
    for dir in dirs {
        let dir = dir.join(&e.suite.name);
        writeln!(
            log,
            "{}",
            fs::read_to_string(dir.join("nextest.jsonl"))?.trim_end()
        )?;
        path_arg(&mut args, "--shard", &dir.join("bundle"))?;
    }
    report_args(e, &mut args, true)?;
    args.push("--".into());
    args.extend(e.suite.nextest.iter().cloned());
    cargo(&e.cwd, &args, None)
}

fn generate_coverage(policy: &Policy, e: &Entry) -> Result<()> {
    let info: Value = read_json(&e.impact_dir.join("build.json"))?;
    let workspace = info["workspace-root"]
        .as_str()
        .ok_or("Missing coverage workspace root")?;
    if Path::new(workspace).canonicalize()? != e.cwd {
        return Err("Coverage build belongs to a different workspace".into());
    }
    let sysroot = checked_at("rustc", &["--print", "sysroot"], &e.cwd)?;
    let version = checked_at("rustc", &["-vV"], &e.cwd)?;
    let host = version
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .ok_or("Rust compiler did not report host triple")?;
    let llvm = Path::new(&sysroot)
        .join("lib/rustlib")
        .join(host)
        .join("bin/llvm-cov");
    let git_root = PathBuf::from(checked_at(
        "git",
        &["rev-parse", "--show-toplevel"],
        &e.cwd,
    )?)
    .canonicalize()?;
    let args:Vec<String>=policy.execute("impact-coverage-args",&json!({"info":info,"cwd":e.cwd,"git_root":git_root,"profile":e.impact_dir.join("aggregate.profdata")}))?;
    for (mode, extra, path) in [
        (
            "show",
            vec![
                "--format=html".into(),
                format!("--output-dir={}", path_text(&e.coverage_dir.join("html"))?),
            ],
            None,
        ),
        (
            "export",
            vec!["--format=lcov".into()],
            Some(e.coverage_dir.join("lcov.info")),
        ),
        (
            "export",
            vec!["--format=text".into()],
            Some(e.coverage_dir.join("coverage.json")),
        ),
    ] {
        let mut command = Command::new(&llvm);
        command
            .arg(mode)
            .args(&args)
            .args(extra)
            .current_dir(&e.cwd)
            .stdin(Stdio::null());
        if let Some(path) = path {
            command.stdout(Stdio::from(fs::File::create(path)?));
        }
        let status = command.status()?;
        if !status.success() {
            return Err(format!("LLVM coverage report failed: {status}").into());
        }
    }
    Ok(())
}
fn analysis(
    policy: &Policy,
    e: &Entry,
    full: bool,
    selective: bool,
    successful: bool,
) -> Result<()> {
    let lines = fs::read_to_string(e.impact_dir.join("nextest.jsonl"))?;
    let selection = if selective {
        None
    } else {
        Some(read_json::<Value>(&e.impact_dir.join("selection.json"))?)
    };
    let result: Value = policy.execute(
        "impact-analysis",
        &json!({"lines":lines,"selection":selection,"full":full}),
    )?;
    if successful
        && let Some(timing) = result["timings"].as_array()
        && !timing.is_empty()
    {
        write_json(&e.timing, timing)?;
    }
    if !selective {
        write_json(&e.impact_dir.join("comparison.json"), &result["comparison"])?;
        summary(result["summary"].as_str().ok_or("Missing impact summary")?)?;
    }
    Ok(())
}
fn collect(e: &Entry, ctx: &Context, selective: bool, full: &mut bool) -> Result<()> {
    fs::create_dir_all(&e.state_dir)?;
    if e.baseline.is_file()
        && let Err(error) = fs::copy(&e.baseline, e.state_dir.join("coverage.db"))
    {
        if selective {
            return Err(error.into());
        }
        warning(&e.suite.name, error);
    }
    check_checkout(e, "preflight")?;
    if selective {
        println!("Executing affected-test selection against retained baseline");
        cargo(
            &e.cwd,
            &full_args(e, true)?,
            Some(&e.impact_dir.join("nextest.jsonl")),
        )?;
        let report: Value = read_json(&e.impact_dir.join("selection.json"))?;
        println!(
            "Affected-test result: {}",
            json!({"cache":report["cache"]["status"],"summary":report["selection"]["summary"]})
        );
        if !report["cache"]["status"]
            .as_str()
            .is_some_and(|s| s.starts_with("hit-"))
        {
            remove(&metadata_path(&e.baseline))?;
        }
    } else {
        if ctx.phase == Phase::Merge {
            merge(e, ctx)?;
        } else {
            cargo(
                &e.cwd,
                &full_args(e, false)?,
                Some(&e.impact_dir.join("nextest.jsonl")),
            )?;
        }
        *full = true;
        check_checkout(e, "collection")?;
        let saved = (|| -> Result<()> {
            fs::copy(e.state_dir.join("coverage.db"), &e.baseline)?;
            if e.suite.affected {
                write_json(&metadata_path(&e.baseline), &json!({"collectedAt":now()?}))?;
            }
            Ok(())
        })();
        if let Err(error) = saved {
            warning(&e.suite.name, error);
        }
    }
    check_checkout(e, "execution")
}
fn heading(e: &Entry) -> Result<()> {
    summary(&format!("\n# Rust test scope: {}\n\n", e.suite.name))
}
fn execute_scope(policy: &Policy, e: &Entry, ctx: &Context) -> Result<bool> {
    heading(e)?;
    println!("Executing test scope: {}", e.suite.name);
    let mut full = false;
    let selective = ctx.phase == Phase::Full && e.suite.affected && use_baseline(policy, e)?;
    let mut failed = if let Err(error) = collect(e, ctx, selective, &mut full) {
        eprintln!("{}: {error}", e.suite.name);
        match checkout_changes(&e.cwd) {
            Ok(changes) if !changes.is_empty() => {
                eprintln!("Checkout status after {}:\n{changes}", e.suite.name);
            }
            Err(error) => warning(&e.suite.name, error),
            _ => (),
        }
        true
    } else {
        false
    };
    if let Err(error) = analysis(policy, e, full, selective, !failed) {
        warning(&e.suite.name, error);
    }
    if e.suite.coverage {
        let status = if full {
            match generate_coverage(policy, e) {
                Ok(()) => "success",
                Err(error) => {
                    warning(&e.suite.name, error);
                    "failure"
                }
            }
        } else {
            "skipped"
        };
        write_json(
            &e.coverage_dir.join("status.json"),
            &json!({"status":status}),
        )?;
    }
    remove(&e.state_dir.join("build"))?;
    remove(&e.impact_dir.join("aggregate.profdata"))?;
    remove(&e.impact_dir.join("build.json"))?;
    if ctx.phase == Phase::Full
        && let Err(error) = doctest(e)
    {
        eprintln!("{} doctests: {error}", e.suite.name);
        failed = true;
    }
    if let Err(error) = check_checkout(e, "reports/doctests") {
        eprintln!("{error}");
        failed = true;
    }
    Ok(failed)
}
fn prune(plan: &Plan) -> Result<()> {
    let active: BTreeSet<_> = plan
        .entries
        .iter()
        .filter_map(|e| e.baseline.file_name())
        .collect();
    for file in fs::read_dir(&plan.baseline_dir)? {
        let file = file?;
        let name = file.file_name();
        let text = name.to_string_lossy();
        let is_db = |s: &str| Path::new(s).extension().is_some_and(|ext| ext == "db");
        let baseline = if is_db(&text) {
            Some(text.as_ref())
        } else {
            text.strip_suffix(".json").filter(|s| is_db(s))
        };
        if let Some(baseline) = baseline
            && !active.contains(std::ffi::OsStr::new(baseline))
        {
            remove(&file.path())?;
        }
    }
    Ok(())
}
fn execute(policy: &Policy, tools: &Tools, plan: &Plan) -> Result<()> {
    match plan.context.phase {
        Phase::Archive => return archive(policy, tools, plan),
        Phase::Shard => return shard(plan),
        Phase::Merge => plan.context.restore_assets()?,
        Phase::Full => (),
    }
    let mut failed = false;
    for e in &plan.entries {
        match execute_scope(policy, e, &plan.context) {
            Ok(scope_failed) => failed |= scope_failed,
            Err(error) => {
                eprintln!("{}: {error}", e.suite.name);
                failed = true;
            }
        }
    }
    if failed {
        return Err("One or more authoritative test scopes failed".into());
    }
    prune(plan)
}
fn summarize(policy: &Policy, plan: &Plan) -> Result<()> {
    for e in plan.entries.iter().filter(|e| e.suite.coverage) {
        heading(e)?;
        let status: Value = read_json(&e.coverage_dir.join("status.json")).unwrap_or(Value::Null);
        let report: Option<Value> = read_json(&e.coverage_dir.join("coverage.json")).ok();
        let markdown:String=policy.execute("impact-coverage-summary",&json!({"report":report,"status":status["status"].as_str().unwrap_or("skipped"),"directory":format!("{} ({})",e.suite.directory,e.suite.name),"artifact_url":env::var("COVERAGE_ARTIFACT_URL").unwrap_or_default(),"artifact_subdir":e.suite.name}))?;
        summary(&markdown)?;
    }
    Ok(())
}

pub fn run(policy: &Policy, args: &[String]) -> Result<()> {
    let tools = Tools::load(policy)?;
    match args {
        [op, rest @ ..] if op == "prepare" && rest.len() <= 1 => prepare(
            policy,
            &tools,
            Context::from_env(policy, &tools.revision)?,
            rest.first().map(String::as_str),
        ),
        [op, rest @ ..] if op == "install" && rest.len() <= 1 => tools.install(
            &Context::from_env(policy, &tools.revision)?,
            rest.first().map(String::as_str),
        ),
        [op] if op == "execute" => execute(policy, &tools, &plan()?),
        [op] if op == "summarize" => summarize(policy, &plan()?),
        _ => Err(
            "usage: ci-host impact prepare [BASELINES]|install [TOOLS]|execute|summarize".into(),
        ),
    }
}
