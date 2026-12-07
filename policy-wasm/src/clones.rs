//! Classify base-relative scanner groups using centrally owned thresholds.
//! Preserve the scanner's report schema and all fields not owned by policy.
use crate::{
    rust_tests,
    workspace::{Kind, resolve},
};
mod annotation_diff;
mod declarations;
pub use annotation_diff::emit_proof;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    error::Error,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
struct Acceptance {
    fingerprint: String,
    reason: String,
}

#[derive(Deserialize)]
struct Config {
    #[serde(default)]
    accept: Vec<Acceptance>,
}

#[derive(Deserialize, Serialize)]
struct Occurrence {
    file: String,
    start_line: usize,
    end_line: usize,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

#[derive(Deserialize, Serialize)]
struct Group {
    tokens: usize,
    fingerprint: String,
    occurrences: Vec<Occurrence>,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

#[derive(Deserialize)]
struct Report {
    new: Vec<Group>,
    smaller: Vec<Group>,
    #[serde(default)]
    annotation_only_diff: bool,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum Tier {
    Test,
    Production,
}

#[derive(Serialize)]
struct ClassifiedGroup {
    #[serde(flatten)]
    group: Group,
    policy_tier: Tier,
    policy_blocking_tokens: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    accept_reason: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    policy_declaration_only: Option<bool>,
}

#[derive(Serialize)]
struct PolicySummary {
    production_blocking_tokens: usize,
    test_blocking_tokens: usize,
    blocking: usize,
    advisory: usize,
    accepted: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    annotation_only_diff: Option<bool>,
}

#[derive(Serialize)]
struct ClassifiedReport {
    new: Vec<ClassifiedGroup>,
    smaller: Vec<ClassifiedGroup>,
    accepted: Vec<ClassifiedGroup>,
    policy: PolicySummary,
    note: String,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

#[derive(Clone, Copy)]
struct Thresholds {
    production: usize,
    testing: usize,
}

impl Thresholds {
    const fn new(production: usize, testing: usize) -> Result<Self, &'static str> {
        if production == 0 || testing < production {
            return Err("test blocking threshold must be >= production threshold > 0");
        }
        Ok(Self {
            production,
            testing,
        })
    }
}

fn parse_accepts(source: &str) -> Result<BTreeMap<String, String>, Box<dyn Error>> {
    let config = toml::from_str::<Config>(source)?;
    let mut result = BTreeMap::new();
    for entry in config.accept {
        if entry.fingerprint.len() != 12
            || !entry
                .fingerprint
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
        {
            return Err("accepted fingerprint must be the 12-digit scanner hex ID".into());
        }
        let reason = entry.reason.trim();
        if reason.chars().count() < 12 {
            return Err(format!(
                "accepted clone {} requires a meaningful reason",
                entry.fingerprint
            )
            .into());
        }
        if result
            .insert(entry.fingerprint.to_ascii_lowercase(), reason.to_owned())
            .is_some()
        {
            return Err(format!("duplicate accepted fingerprint {}", entry.fingerprint).into());
        }
    }
    Ok(result)
}

fn accepted_fingerprints(root: &Path) -> Result<BTreeMap<String, String>, Box<dyn Error>> {
    let file =
        resolve(root, Some(root), ".doppelscan.toml").ok_or("invalid .doppelscan.toml path")?;
    if file.kind != Kind::File {
        return Ok(BTreeMap::new());
    }
    parse_accepts(&fs::read_to_string(file.path)?)
}

fn test_file(relative: &str) -> bool {
    let path = Path::new(relative);
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    if path.parent().is_some_and(|parent| {
        parent.components().any(|part| {
            part.as_os_str().to_str().is_some_and(|name| {
                matches!(
                    name.to_ascii_lowercase().as_str(),
                    "test" | "tests" | "__tests__" | "spec" | "specs"
                )
            })
        })
    }) {
        return true;
    }
    let name = name.to_ascii_lowercase();
    matches!(name.as_str(), "tests.rs" | "test.rs" | "conftest.py")
        || ["test_", "test-", "smoke-", "spec_"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
        || [
            "_test.rs",
            "_test.py",
            ".test.js",
            ".test.ts",
            ".test.jsx",
            ".test.tsx",
            ".spec.js",
            ".spec.ts",
            ".spec.jsx",
            ".spec.tsx",
            ".spec.py",
            ".spec.sh",
        ]
        .iter()
        .any(|suffix| name.ends_with(suffix))
}

struct Classifier<'a> {
    root: &'a Path,
    scan_root: &'a Path,
    thresholds: Thresholds,
    accepts: BTreeMap<String, String>,
    rust_cache: BTreeMap<PathBuf, Vec<(usize, usize)>>,
    declarations_cache: BTreeMap<PathBuf, Vec<(usize, usize)>>,
}

impl Classifier<'_> {
    fn test_occurrence(&mut self, item: &Occurrence) -> bool {
        let Some(file) = resolve(self.root, Some(self.scan_root), &item.file)
            .filter(|file| file.kind == Kind::File && file.path.starts_with(self.scan_root))
        else {
            return false;
        };
        if test_file(&item.file) {
            return true;
        }
        if Path::new(&item.file)
            .extension()
            .is_none_or(|ext| ext != "rs")
        {
            return false;
        }
        let ranges = self.rust_cache.entry(file.path).or_insert_with_key(|path| {
            fs::read_to_string(path)
                .map_or_else(|_| Vec::new(), |source| rust_tests::test_ranges(&source))
        });
        rust_tests::contains(ranges, item.start_line, item.end_line)
    }

    fn declaration_occurrence(&mut self, item: &Occurrence) -> bool {
        let Some(file) = resolve(self.root, Some(self.scan_root), &item.file)
            .filter(|file| file.kind == Kind::File && file.path.starts_with(self.scan_root))
        else {
            return false;
        };
        if file.path.extension().is_none_or(|ext| ext != "rs") {
            return false;
        }
        let ranges = self
            .declarations_cache
            .entry(file.path)
            .or_insert_with_key(|path| {
                fs::read_to_string(path)
                    .map_or_else(|_| Vec::new(), |source| declarations::ranges(&source))
            });
        rust_tests::contains(ranges, item.start_line, item.end_line)
    }

    fn apply(&mut self, report: Report) -> ClassifiedReport {
        let Report {
            new,
            smaller,
            annotation_only_diff,
            mut extra,
        } = report;
        let mut blocked = Vec::new();
        let mut advisory = Vec::new();
        let mut accepted = Vec::new();
        for mut group in new.into_iter().chain(smaller) {
            let (tier, threshold) = if !group.occurrences.is_empty()
                && group
                    .occurrences
                    .iter()
                    .all(|item| self.test_occurrence(item))
            {
                (Tier::Test, self.thresholds.testing)
            } else {
                (Tier::Production, self.thresholds.production)
            };
            group.extra.remove("policy_tier");
            group.extra.remove("policy_blocking_tokens");
            group.extra.remove("policy_declaration_only");
            let mut classified = ClassifiedGroup {
                accept_reason: group.extra.remove("accept_reason"),
                group,
                policy_tier: tier,
                policy_blocking_tokens: threshold,
                policy_declaration_only: None,
            };
            if let Some(reason) = self
                .accepts
                .get(&classified.group.fingerprint.to_ascii_lowercase())
            {
                classified.accept_reason = Some(Value::String(reason.clone()));
                accepted.push(classified);
            } else if classified.group.tokens >= threshold && !annotation_only_diff {
                if !classified.group.occurrences.is_empty()
                    && classified
                        .group
                        .occurrences
                        .iter()
                        .all(|item| self.declaration_occurrence(item))
                {
                    classified.policy_declaration_only = Some(true);
                    advisory.push(classified);
                } else {
                    blocked.push(classified);
                }
            } else {
                advisory.push(classified);
            }
        }
        for field in ["policy", "note", "accepted"] {
            extra.remove(field);
        }
        let policy = PolicySummary {
            production_blocking_tokens: self.thresholds.production,
            test_blocking_tokens: self.thresholds.testing,
            blocking: blocked.len(),
            advisory: advisory.len(),
            accepted: accepted.len(),
            annotation_only_diff: annotation_only_diff.then_some(true),
        };
        let note = if annotation_only_diff {
            format!(
                "{} clone groups remain advisory because the verified Git diff changes only existing Rust must-use explanations; no executable duplication was introduced.",
                advisory.len()
            )
        } else {
            format!(
                "{} new clone groups remain advisory under their {}-token production / {}-token test thresholds; {} explicitly accepted by documented fingerprint.",
                advisory
                    .iter()
                    .filter(|group| group.policy_declaration_only.is_none())
                    .count(),
                self.thresholds.production,
                self.thresholds.testing,
                accepted.len()
            )
        };
        let declaration_only = advisory
            .iter()
            .filter(|group| group.policy_declaration_only == Some(true))
            .count();
        let note = if declaration_only == 0 {
            note
        } else {
            format!(
                "{note} {declaration_only} otherwise-blocking groups are advisory because every occurrence is structurally proven to be a Rust field declaration, not executable code."
            )
        };
        ClassifiedReport {
            new: blocked,
            smaller: advisory,
            accepted,
            policy,
            note,
            extra,
        }
    }
}

fn classify_report(
    root: &Path,
    scan_root: &Path,
    production: usize,
    testing: usize,
    input: impl io::Read,
) -> Result<ClassifiedReport, Box<dyn Error>> {
    let thresholds = Thresholds::new(production, testing)?;
    let scan_path = scan_root.to_str().ok_or("scan root is not UTF-8")?;
    let scan = resolve(root, Some(root), scan_path)
        .filter(|file| file.kind == Kind::Directory && file.path.starts_with(root))
        .ok_or("scan root must be a checkout directory")?;
    let mut classifier = Classifier {
        root,
        scan_root: &scan.path,
        thresholds,
        accepts: accepted_fingerprints(root)?,
        rust_cache: BTreeMap::new(),
        declarations_cache: BTreeMap::new(),
    };
    let report = serde_json::from_reader(input)?;
    Ok(classifier.apply(report))
}

pub fn classify(
    root: &Path,
    scan_root: &Path,
    production: usize,
    testing: usize,
) -> Result<(), Box<dyn Error>> {
    let result = classify_report(root, scan_root, production, testing, io::stdin().lock())?;
    let mut output = io::BufWriter::new(io::stdout().lock());
    serde_json::to_writer_pretty(&mut output, &result)?;
    output.write_all(b"\n")?;
    output.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_validate_ids_reasons_and_duplicates() -> Result<(), Box<dyn Error>> {
        let valid =
            "[[accept]]\nfingerprint = \"ABCDEF123456\"\nreason = \"A meaningful reason\"\n";
        assert_eq!(
            parse_accepts(valid)?
                .get("abcdef123456")
                .map(String::as_str),
            Some("A meaningful reason")
        );
        assert!(parse_accepts(&valid.repeat(2)).is_err());
        assert!(parse_accepts(&valid.replace("ABCDEF123456", "bad")).is_err());
        assert!(parse_accepts(&valid.replace("A meaningful reason", "bad")).is_err());
        Ok(())
    }

    #[test]
    fn filename_rules() {
        for file in [
            "src/math.spec.ts",
            "tests/unusual-code.rs",
            "src/test_oracle.py",
            "runtime/smoke-real.sh",
        ] {
            assert!(test_file(file));
        }
        assert!(!test_file("src/math.rs"));
        assert!(Thresholds::new(100, 99).is_err());
    }
}

#[cfg(all(test, not(target_os = "wasi")))]
mod acceptance {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct Fixture(PathBuf);

    impl Fixture {
        fn create() -> io::Result<Self> {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let root = std::env::temp_dir().canonicalize()?;
            loop {
                let id = NEXT.fetch_add(1, Ordering::Relaxed);
                let path = root.join(format!("ci-policy-clones-{}-{id}", std::process::id()));
                match fs::create_dir(&path) {
                    Ok(()) => return Ok(Self(path)),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
                    Err(error) => return Err(error),
                }
            }
        }

        fn write(&self, path: &str, content: &str) -> io::Result<()> {
            let path = self.0.join(path);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(path, content)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[derive(Deserialize)]
    struct Corpus {
        schema: u32,
        cases: Vec<Case>,
    }

    #[derive(Deserialize)]
    struct Case {
        name: String,
        files: BTreeMap<String, String>,
        config: Option<String>,
        scan_root: String,
        production: usize,
        testing: usize,
        input: Value,
        expected: Option<Value>,
        error: Option<String>,
    }

    #[test]
    fn frozen_classification_corpus() -> Result<(), Box<dyn Error>> {
        let corpus: Corpus =
            serde_json::from_str(include_str!("../tests/golden/clone-policy.json"))?;
        assert_eq!(corpus.schema, 1);
        assert_eq!(corpus.cases.len(), 23);
        for case in corpus.cases {
            let fixture = Fixture::create()?;
            for (file, content) in &case.files {
                fixture.write(file, content)?;
            }
            if let Some(config) = &case.config {
                fixture.write(".doppelscan.toml", config)?;
            }
            let scan = fixture.0.join(&case.scan_root);
            fs::create_dir_all(&scan)?;
            let input = serde_json::to_vec(&case.input)?;
            let result = classify_report(
                &fixture.0,
                &scan,
                case.production,
                case.testing,
                input.as_slice(),
            );
            match (case.expected, case.error, result) {
                (Some(expected), None, Ok(actual)) => {
                    assert_eq!(serde_json::to_value(actual)?, expected, "{}", case.name);
                }
                (None, Some(expected), Err(actual)) => {
                    if !case.name.contains("not-table") {
                        assert!(
                            actual.to_string().contains(&expected),
                            "{}: {actual}",
                            case.name
                        );
                    }
                }
                (_, _, Err(error)) => return Err(format!("{}: {error}", case.name).into()),
                _ => {
                    return Err(
                        format!("{}: expected rejection or invalid fixture", case.name).into(),
                    );
                }
            }
        }
        Ok(())
    }
}
