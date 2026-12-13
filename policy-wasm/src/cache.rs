use crate::{
    shell::{Scanner, cargo_action_compiles, working_dir},
    workflow::{external_ref, full_sha, pinned},
    yaml::{Node, field, get, parse_with_merges, scalar},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

const WORKFLOW: &str = "codeandsolder/ci-workflows/.github/workflows/rust-sccache.yml@";
const STRICT: &str = "codeandsolder/rust-skills2/.github/workflows/strict-rust.yml@";
const SETUP: &str = "codeandsolder/ci-workflows/.github/actions/setup-sccache@";
const FINALIZE: &str = "codeandsolder/ci-workflows/.github/actions/finalize-sccache@";
const PROVIDER: &str = "codeandsolder/ci-workflows";

#[derive(Default)]
struct ProviderCheckouts {
    paths: BTreeSet<String>,
}

impl ProviderCheckouts {
    fn observe(&mut self, step: &Node<'_>) {
        let Some(uses) = field(step, "uses") else {
            return;
        };
        if !uses.starts_with("actions/checkout@") {
            return;
        }
        let options = get(step, "with");
        let path = options.and_then(|opts| field(opts, "path")).unwrap_or(".");
        let path = if path == "." {
            "./".to_owned()
        } else {
            format!("./{path}/")
        };
        self.paths.remove(&path);
        if !pinned(uses, "actions/checkout@") {
            return;
        }
        let repo = options.and_then(|opts| field(opts, "repository"));
        let reference = options.and_then(|opts| field(opts, "ref"));
        let trusted = if path == "./" {
            repo.is_none() && reference.is_none()
        } else {
            repo == Some("${{ job.workflow_repository }}")
                && reference == Some("${{ job.workflow_sha }}")
        };
        if trusted {
            self.paths.insert(path);
        }
    }

    fn contains_action(&self, uses: &str, action: &str) -> bool {
        self.paths
            .iter()
            .any(|path| uses == format!("{path}.github/actions/{action}"))
    }
}

fn reusable_violation(uses: &str, strict_ref: Option<&str>) -> Option<String> {
    if uses.starts_with(WORKFLOW) && !pinned(uses, WORKFLOW) {
        return Some("shared Rust CI ref must be a full commit SHA".into());
    }
    if let Some(reference) = external_ref(uses, STRICT) {
        if !full_sha(reference) {
            return Some("strict Rust workflow ref must be a full commit SHA".into());
        }
        if let Some(expected) = strict_ref
            && reference != expected
        {
            let actual_short = reference.chars().take(12).collect::<String>();
            let expected_short = expected.chars().take(12).collect::<String>();
            return Some(format!(
                "strict Rust workflow uses {actual_short}, but the executing gate is {expected_short}"
            ));
        }
    }
    None
}

fn action_compiles(step: &Node<'_>) -> bool {
    let Some(uses) = field(step, "uses") else {
        return false;
    };
    let lower = uses.to_ascii_lowercase();
    if uses.starts_with("./") {
        return ["rust-strict", "cargo-build", "cargo-test", "clippy"]
            .iter()
            .any(|token| lower.contains(token));
    }
    if lower.starts_with("actions-rs/cargo@") {
        let args = get(step, "with");
        let command = args
            .and_then(|args| field(args, "command"))
            .unwrap_or_default();
        let flags = args
            .and_then(|args| field(args, "args"))
            .unwrap_or_default();
        return cargo_action_compiles(command, flags);
    }
    lower.starts_with("houseabsolute/actions-rust-cross@")
}

fn inspect_step(
    scanner: &Scanner,
    root: &Path,
    job: &Node<'_>,
    step: &Node<'_>,
) -> (bool, BTreeSet<String>) {
    let mut compiles = action_compiles(step);
    let Some(run) = field(step, "run") else {
        return (compiles, BTreeSet::new());
    };
    let default_dir = get(job, "defaults")
        .and_then(|defaults| get(defaults, "run"))
        .and_then(|run| get(run, "working-directory"));
    let cwd = get(step, "working-directory").or(default_dir).map_or_else(
        || Some(root.to_owned()),
        |value| scalar(value).and_then(|path| working_dir(root, path)),
    );
    // Even if the working directory is dynamic, still recognize inline
    // compiler commands, but cannot follow repository-relative scripts.
    let findings = scanner.inspect(run, root, cwd.as_deref());
    compiles |= findings.compiles;
    let unknown = if cwd.is_some() {
        findings.unresolved
    } else if !findings.unresolved.is_empty() || run.contains("./") || run.contains(".sh") {
        BTreeSet::from(["dynamic working-directory for shell script invocation".into()])
    } else {
        BTreeSet::new()
    };
    (compiles, unknown)
}

#[derive(Default)]
struct Lifecycle {
    first_rust: Option<usize>,
    last_rust: Option<usize>,
    first_setup: Option<usize>,
    finalizers: Vec<(usize, bool)>,
    unresolved: BTreeMap<usize, BTreeSet<String>>,
    legacy_cache: usize,
}

impl Lifecycle {
    fn record_step(
        &mut self,
        index: usize,
        step: &Node<'_>,
        compiles: bool,
        unknown: BTreeSet<String>,
        provider_checkouts: &ProviderCheckouts,
    ) {
        if compiles || !unknown.is_empty() {
            self.first_rust.get_or_insert(index);
            self.last_rust = Some(index);
        }
        if !unknown.is_empty() {
            self.unresolved.insert(index, unknown);
        }
        if let Some(uses) = field(step, "uses") {
            if pinned(uses, SETUP) || provider_checkouts.contains_action(uses, "setup-sccache") {
                self.first_setup.get_or_insert(index);
            }
            if pinned(uses, FINALIZE)
                || provider_checkouts.contains_action(uses, "finalize-sccache")
            {
                self.finalizers.push((
                    index,
                    field(step, "if").is_some_and(|value| value.trim() == "always()"),
                ));
            }
            self.legacy_cache += usize::from(
                uses.to_ascii_lowercase()
                    .starts_with("swatinem/rust-cache@"),
            );
        }
    }

    fn violations(self, label: &str, out: &mut Vec<String>) {
        for _ in 0..self.legacy_cache {
            out.push(format!(
                "{label}: Swatinem/rust-cache is forbidden; use canonical sccache"
            ));
        }
        if self.first_setup.is_none() {
            for (index, unknowns) in self.unresolved {
                for reason in unknowns {
                    out.push(format!(
                        "{label}: step {index}: {reason}; canonical sccache required"
                    ));
                }
            }
        }
        let (Some(first), Some(last)) = (self.first_rust, self.last_rust) else {
            return;
        };
        match self.first_setup {
            None => out.push(format!(
                "{label}: Rust job is missing canonical setup-sccache"
            )),
            Some(setup) if setup > first => {
                out.push(format!("{label}: setup-sccache runs after Rust tooling"));
            }
            Some(_) => (),
        }
        match self.finalizers.last() {
            None => out.push(format!(
                "{label}: Rust job is missing canonical finalize-sccache"
            )),
            Some((index, _)) if *index < last => out.push(format!(
                "{label}: finalize-sccache runs before the last Rust tooling step"
            )),
            Some(_) => {
                for (_, always) in self.finalizers {
                    if !always {
                        out.push(format!("{label}: finalize-sccache must use if: always()"));
                    }
                }
            }
        }
    }
}

fn inspect_job(
    scanner: &Scanner,
    root: &Path,
    label: &str,
    job: &Node<'_>,
    strict_ref: Option<&str>,
    provider: bool,
    out: &mut Vec<String>,
) {
    if let Some(uses) = field(job, "uses") {
        if let Some(problem) = reusable_violation(uses, strict_ref) {
            out.push(format!("{label}: {problem}"));
        }
        return;
    }
    let Some(steps) = get(job, "steps").and_then(Node::as_vec) else {
        return;
    };
    let mut lifecycle = Lifecycle::default();
    let mut provider_checkouts = ProviderCheckouts::default();
    for (index, step) in steps.iter().enumerate() {
        if step.as_mapping().is_some() {
            let (compiles, unknown) = inspect_step(scanner, root, job, step);
            if provider {
                provider_checkouts.observe(step);
            }
            lifecycle.record_step(index, step, compiles, unknown, &provider_checkouts);
        }
    }
    lifecycle.violations(label, out);
}

/// Enforce the source-only command contract before executing caller scripts.
pub fn source_command(root: &Path) -> Result<(), Box<dyn std::error::Error>> {
    use std::io::Read;
    let mut command = String::new();
    std::io::stdin().read_to_string(&mut command)?;
    let findings = Scanner::new()?.inspect(&command, root, Some(root));
    if findings.compiles || !findings.unresolved.is_empty() {
        return Err(format!("Source-only validation may not invoke Rust compilation or unresolved shell programs: {:?}", findings.unresolved).into());
    }
    Ok(())
}

pub fn inspect(
    root: &Path,
    strict_ref: Option<&str>,
    repository: &str,
    paths: Vec<PathBuf>,
) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let scanner = Scanner::new()?;
    let mut violations = Vec::new();
    for path in paths {
        let relative = path.strip_prefix(root)?.display();
        let source = fs::read_to_string(&path)?;
        let doc = match parse_with_merges(&source) {
            Ok(doc) => doc,
            Err(error) => {
                violations.push(format!("{relative}: invalid YAML: {error}"));
                continue;
            }
        };
        let Some(jobs) = get(&doc, "jobs").and_then(Node::as_mapping) else {
            continue;
        };
        for (name, job) in jobs {
            if let Some(name) = scalar(name)
                && job.as_mapping().is_some()
            {
                inspect_job(
                    &scanner,
                    root,
                    &format!("{relative}:{name}"),
                    job,
                    strict_ref,
                    repository == PROVIDER,
                    &mut violations,
                );
            }
        }
    }
    Ok(violations)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trust_refs() {
        assert!(full_sha(&"a".repeat(40)));
        assert!(!full_sha(&"A".repeat(40)));
        assert!(
            reusable_violation(
                &format!("{STRICT}{}", "a".repeat(40)),
                Some(&"b".repeat(40))
            )
            .is_some()
        );
        assert_eq!(
            reusable_violation(&format!("{WORKFLOW}{}", "a".repeat(40)), None),
            None
        );
    }

    #[test]
    fn command_discovery() -> Result<(), regex::Error> {
        let scanner = Scanner::new()?;
        let root = Path::new("/workspace");
        assert!(
            scanner
                .inspect("env MODE=build cargo +nightly test", root, Some(root))
                .compiles
        );
        assert!(
            !scanner
                .inspect("cargo fmt; cargo metadata", root, Some(root))
                .compiles
        );
        assert!(
            scanner
                .inspect("bash <<'EOF'\ncargo build\nEOF", root, Some(root))
                .compiles
        );
        assert!(
            !scanner
                .inspect("cat <<'EOF'\ncargo build\nEOF", root, Some(root))
                .compiles
        );
        Ok(())
    }

    #[test]
    fn multiline_quoted_arguments_are_not_shell_commands() -> Result<(), regex::Error> {
        let scanner = Scanner::new()?;
        let root = Path::new("/workspace");
        for source in [
            "awk '\n/^name[[:space:]]*=/ { name = $2 }\n/^version/ { print $2 }\n' Cargo.lock",
            "printf '\n./missing.sh\ncargo build\n'",
            "printf \"\n./missing.sh\ncargo build\n\"",
        ] {
            let findings = scanner.inspect(source, root, Some(root));
            assert!(!findings.compiles);
            assert!(findings.unresolved.is_empty(), "{:?}", findings.unresolved);
        }
        for source in [
            "bash -c 'echo starting\ncargo test --locked\n'",
            "printf 'data\n'\ncargo build --locked",
            "printf 'data\n'; cargo build --locked",
        ] {
            let findings = scanner.inspect(source, root, Some(root));
            assert!(findings.compiles, "{source}");
        }
        Ok(())
    }
}

#[cfg(all(test, not(target_os = "wasi")))]
#[path = "../tests/native/cache.rs"]
mod acceptance;
