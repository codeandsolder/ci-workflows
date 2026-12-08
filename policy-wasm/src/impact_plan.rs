//! Portable validation of unified test scopes and coverage source identities.
use crate::{impact_types::Suite, suite_plan, workspace};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    io,
    path::Path,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
fn dot() -> String {
    ".".into()
}
fn cargo_defaults() -> Vec<String> {
    vec!["--workspace".into(), "--locked".into()]
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Input {
    name: String,
    #[serde(default = "dot")]
    directory: String,
    #[serde(default = "cargo_defaults")]
    cargo: Vec<String>,
    #[serde(default)]
    nextest: Vec<String>,
    doctests: Option<Vec<String>>,
    coverage: Option<bool>,
    #[serde(default)]
    continuous: bool,
    coverage_workspace_root: Option<String>,
    timing_seed: Option<String>,
    #[serde(default)]
    affected: bool,
    #[serde(default)]
    prune_targets: bool,
}

fn path_relative(value: &str) -> bool {
    !value.is_empty()
        && !Path::new(value).is_absolute()
        && !value.contains(['\0', '\r', '\n', '\\'])
        && !value.split('/').any(|p| p == "..")
}
fn arguments(args: &[String]) -> Result<()> {
    const RESERVED: &[&str] = &[
        "--manifest-path",
        "--target-dir",
        "--build-dir",
        "--no-run",
        "--message-format",
        "--message-format-version",
        "--no-tests",
        "--fail-fast",
        "--no-fail-fast",
        "--max-fail",
        "--rerun",
        "--partition",
        "--archive-file",
        "--binaries-metadata",
        "--cargo-metadata",
        "--workspace-remap",
        "--target-dir-remap",
        "--build-dir-remap",
    ];
    for arg in args {
        if arg.is_empty()
            || arg.contains('\0')
            || arg == "--"
            || RESERVED.contains(&arg.split('=').next().unwrap_or_default())
        {
            return Err(
                format!("Test scope argument would override provider execution: {arg}").into(),
            );
        }
    }
    Ok(())
}
fn source_root(value: &str) -> bool {
    Path::new(value).is_absolute() && value != "/" && !value.contains(['\0', '\r', '\n', ','])
}
fn suites(root: &Path, inputs: &[Input]) -> Result<Vec<Suite>> {
    if inputs.is_empty() {
        return Err("test-suites must be a nonempty JSON array".into());
    }
    let mut names = BTreeSet::new();
    let mut result = Vec::new();
    for input in inputs {
        suite_plan::name(&mut names, &input.name)?;
        let directory = workspace::relative_directory(root, &input.directory)?;
        let coverage = input.coverage.unwrap_or(!input.affected);
        if input.affected && coverage {
            return Err("affected execution cannot report full-suite coverage".into());
        }
        if input.prune_targets && !input.affected {
            return Err("prune-targets requires affected execution".into());
        }
        if input
            .coverage_workspace_root
            .as_deref()
            .is_some_and(|v| !source_root(v))
        {
            return Err(
                "coverage-workspace-root must be an absolute non-root source prefix".into(),
            );
        }
        if input
            .timing_seed
            .as_deref()
            .is_some_and(|v| !path_relative(v))
        {
            return Err("timing-seed must be a workspace-relative file".into());
        }
        arguments(&input.cargo)?;
        arguments(&input.nextest)?;
        if let Some(args) = &input.doctests {
            arguments(args)?;
        }
        result.push(Suite {
            name: input.name.clone(),
            directory,
            cargo: input.cargo.clone(),
            nextest: input.nextest.clone(),
            doctests: input.doctests.clone(),
            coverage,
            continuous: input.continuous.into(),
            coverage_workspace_root: input.coverage_workspace_root.clone(),
            timing_seed: input.timing_seed.clone(),
            affected: input.affected,
            prune_targets: input.prune_targets,
        });
    }
    Ok(result)
}

fn assets(paths: Vec<String>) -> Result<Vec<String>> {
    let mut seen = BTreeSet::new();
    for path in &paths {
        if !path_relative(path)
            || path
                .split('/')
                .any(|p| p.is_empty() || p == "." || p.starts_with('-'))
            || !seen.insert(path.as_str())
        {
            return Err("test-archive-assets must contain unique target-relative paths".into());
        }
    }
    for path in &paths {
        if path
            .match_indices('/')
            .any(|(i, _)| seen.contains(&path[..i]))
        {
            return Err("test-archive-assets must not overlap".into());
        }
    }
    Ok(paths)
}

#[derive(Deserialize)]
struct Coverage {
    info: Value,
    cwd: String,
    git_root: String,
    profile: String,
}

fn coverage(input: &Coverage) -> Result<Vec<String>> {
    let objects = input.info["coverage-objects"]
        .as_array()
        .filter(|v| !v.is_empty())
        .ok_or("Collector did not report coverage objects")?;
    let objects: Vec<_> = objects
        .iter()
        .map(|v| {
            v.as_str()
                .filter(|p| Path::new(p).is_absolute())
                .ok_or("Invalid coverage object path")
        })
        .collect::<std::result::Result<_, _>>()?;
    let mut roots = BTreeSet::from([input.cwd.as_str(), input.git_root.as_str()]);
    let mut mappings = BTreeMap::new();
    for (field, to) in [
        ("coverage-git-root", input.git_root.as_str()),
        ("coverage-workspace-root", input.cwd.as_str()),
        ("canonical-coverage-workspace-root", input.cwd.as_str()),
    ] {
        let value = input
            .info
            .get(field)
            .ok_or("Missing coverage source root")?;
        if value.is_null() {
            continue;
        }
        let from = value
            .as_str()
            .filter(|v| source_root(v))
            .ok_or("Invalid coverage source root")?;
        if !source_root(to) {
            return Err("Invalid consumer source root".into());
        }
        roots.insert(from);
        if from != to && mappings.insert(from, to).is_some_and(|old| old != to) {
            return Err("Conflicting coverage path equivalence".into());
        }
    }
    let mut mappings: Vec<_> = mappings.into_iter().collect();
    mappings.sort_by_key(|(from, _)| std::cmp::Reverse(from.len()));
    let mut args = vec![format!("--instr-profile={}", input.profile)];
    args.extend(
        mappings
            .into_iter()
            .map(|(from, to)| format!("--path-equivalence={from},{to}")),
    );
    let paths: Vec<_> = roots
        .into_iter()
        .map(|p| format!("{}/", regex::escape(p)))
        .collect();
    args.push(format!("--include-filename-regex=^({})", paths.join("|")));
    let (first, rest) = objects.split_first().ok_or("Missing coverage objects")?;
    args.push((*first).into());
    args.extend(rest.iter().map(|p| format!("--object={p}")));
    Ok(args)
}

#[derive(Deserialize)]
struct Baseline {
    affected: bool,
    available: bool,
    ref_type: String,
    event: String,
    collected_at: Option<u64>,
    now: u64,
}

fn baseline(b: &Baseline) -> bool {
    b.affected
        && b.available
        && b.ref_type != "tag"
        && b.event != "workflow_dispatch"
        && b.collected_at
            .and_then(|t| b.now.checked_sub(t))
            .is_some_and(|age| age < 86_400_000)
}

pub fn execute(root: &Path, mode: &str) -> Result<()> {
    let result = match mode {
        "impact-suites" => json!(suites(
            root,
            &serde_json::from_reader::<_, Vec<Input>>(io::stdin().lock())?
        )?),
        "impact-assets" => json!(assets(serde_json::from_reader(io::stdin().lock())?)?),
        "impact-coverage-args" => json!(coverage(&serde_json::from_reader(io::stdin().lock())?)?),
        "impact-baseline" => json!(baseline(&serde_json::from_reader(io::stdin().lock())?)),
        _ => return Err("Unknown test-impact planning operation".into()),
    };
    serde_json::to_writer(io::stdout().lock(), &result)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixture::Fixture;
    #[test]
    fn scope_rules_and_archive_paths() -> Result<()> {
        let f = Fixture::create()?;
        f.write("nested workspace/Cargo.toml", "[workspace]")?;
        let root = f.root();
        let parsed = suites(
            root,
            &serde_json::from_value::<Vec<Input>>(
                json!([{"name":"unit","directory":"nested workspace","cargo":["--locked","--cargo-profile","fast"],"nextest":["-E","test(example name)"],"doctests":["--workspace"]},{"name":"selected","affected":true,"prune-targets":true}]),
            )?,
        )?;
        assert_eq!(parsed[0].nextest, ["-E", "test(example name)"]);
        assert!(parsed[0].coverage && !parsed[1].coverage && parsed[1].prune_targets);
        for raw in [
            json!([]),
            json!([{"name":"../out"}]),
            json!([{"name":"bad","directory":"../out"}]),
            json!([{"name":"bad","affected":true,"coverage":true}]),
            json!([{"name":"bad","prune-targets":true}]),
            json!([{"name":"bad","nextest":["--message-format=json"]}]),
            json!([{"name":"bad","timing-seed":"/tmp/seed"}]),
            json!([{"name":"bad"},{"name":"bad"}]),
        ] {
            assert!(suites(root, &serde_json::from_value::<Vec<Input>>(raw)?).is_err());
        }
        assert_eq!(
            assets(vec![
                "scheduler-dashboard/pkg".into(),
                "fixture/data".into()
            ])?
            .len(),
            2
        );
        for paths in [
            ["a", "a/b"],
            ["a", "a"],
            ["a", "../b"],
            ["a", "-C"],
            ["a", "a//b"],
        ] {
            assert!(assets(paths.map(str::to_owned).to_vec()).is_err());
        }
        Ok(())
    }
    #[test]
    fn coverage_preserves_exact_objects_and_longest_prefix_first() -> Result<()> {
        let mut input = Coverage {
            info: json!({"coverage-objects":["/objects/first","/objects/second"],"coverage-git-root":"/producer","coverage-workspace-root":"/producer/nested","canonical-coverage-workspace-root":"/build"}),
            cwd: "/consumer/nested".into(),
            git_root: "/consumer".into(),
            profile: "/profile".into(),
        };
        let args = coverage(&input)?;
        assert_eq!(args[0], "--instr-profile=/profile");
        assert_eq!(
            args[1],
            "--path-equivalence=/producer/nested,/consumer/nested"
        );
        assert!(args.contains(&"--path-equivalence=/build,/consumer/nested".into()));
        assert_eq!(
            args[args.len() - 2..],
            ["/objects/first", "--object=/objects/second"]
        );
        input.info["coverage-objects"] = json!(["relative"]);
        assert!(coverage(&input).is_err());
        Ok(())
    }
    #[test]
    fn baseline_expiry_and_release_backstop() {
        let mut b = Baseline {
            affected: true,
            available: true,
            ref_type: String::new(),
            event: String::new(),
            collected_at: Some(1_000),
            now: 2_000,
        };
        assert!(baseline(&b));
        b.event = "workflow_dispatch".into();
        assert!(!baseline(&b));
        b.event.clear();
        b.now = 86_401_000;
        assert!(!baseline(&b));
        b.now = 999;
        assert!(!baseline(&b));
    }
}
