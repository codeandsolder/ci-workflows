//! Fetch report artifacts and logs. All selection, normalization and
//! aggregation lives in the portable fleet-dependency policy.
use super::{Policy, Result, checked, github, runner_io};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::Command,
};

const PREFIX: &str = "rust-dependency-health-*";
fn object(value: Value) -> Result<serde_json::Map<String, Value>> {
    match value {
        Value::Object(object) => Ok(object),
        _ => Err("Expected report object".into()),
    }
}
fn combine(mut left: Value, right: Value) -> Result<Value> {
    left.as_object_mut()
        .ok_or("Invalid report result")?
        .extend(object(right)?);
    Ok(left)
}
fn result_files(root: &Path, files: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            result_files(&entry.path(), files)?;
        } else if kind.is_file() && entry.file_name() == "results.json" {
            files.push(entry.path());
        }
    }
    Ok(())
}
struct Scratch(PathBuf);
impl Scratch {
    fn new(parent: &Path) -> Result<Self> {
        let path = checked(
            "mktemp",
            Command::new("mktemp")
                .arg("-d")
                .arg(parent.join(".download-XXXXXXXX"))
                .output()?,
        )?;
        Ok(Self(PathBuf::from(path.trim_end())))
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
struct Collector<'a> {
    policy: &'a Policy,
    repo: String,
    output: &'a Path,
    private: bool,
    artifacts: Vec<Value>,
    errors: Vec<String>,
}
impl Collector<'_> {
    fn groups(
        &self,
        runs: &Value,
        artifacts: &[Value],
        branch: Option<&str>,
    ) -> Result<Vec<Vec<Value>>> {
        self.policy.execute(
            "fleet-dependency",
            &json!({"op":"groups","runs":runs,"artifacts":artifacts,"branch":branch}),
        )
    }
    fn normalize(&self, reports: &[Value], source: &Value) -> Result<Vec<Value>> {
        self.policy.execute(
            "fleet-dependency",
            &json!({"op":"reports","reports":reports,"source":source}),
        )
    }
    fn download(&mut self, id: u64, source: &Value) -> Result<Vec<Value>> {
        let temp = Scratch::new(self.output)?;
        github::gh(
            &[
                "run",
                "download",
                &id.to_string(),
                "-R",
                &self.repo,
                "-D",
                runner_io::path_text(&temp.0)?,
                "-p",
                PREFIX,
            ],
            90,
        )?;
        let mut paths = Vec::new();
        result_files(&temp.0, &mut paths)?;
        paths.sort();
        let mut raw = Vec::new();
        for path in paths {
            match runner_io::read_json(&path) {
                Ok(report) => raw.push(report),
                Err(error) => self
                    .errors
                    .push(format!("Invalid result in artifact {id}: {error}")),
            }
        }
        let source = combine(source.clone(), json!({"type":"artifact"}))?;
        self.normalize(&raw, &source)
    }
    fn logs(&self, id: u64, source: &Value) -> Result<Vec<Value>> {
        let run_id = id.to_string();
        let jobs: Value = serde_json::from_str(&github::gh(
            &["run", "view", &run_id, "-R", &self.repo, "--json", "jobs"],
            90,
        )?)?;
        let selected: Vec<u64> = self.policy.execute(
            "fleet-dependency",
            &json!({"op":"jobs","jobs":jobs["jobs"]}),
        )?;
        let mut reports = Vec::new();
        for job in selected {
            let log = github::gh(
                &[
                    "run",
                    "view",
                    &run_id,
                    "-R",
                    &self.repo,
                    "--job",
                    &job.to_string(),
                    "--log",
                ],
                90,
            )?;
            let source = combine(source.clone(), json!({"type":"log","jobId":job}))?;
            let found: Vec<Value> = self.policy.execute(
                "fleet-dependency",
                &json!({"op":"logs","log":log,"source":source}),
            )?;
            reports.extend(found);
        }
        Ok(reports)
    }
    fn read_run(&mut self, run: &Value) -> Result<Vec<Value>> {
        let id = github::id(run, "id")?;
        let source = json!({"runId":id,"branch":run["head_branch"],"sha":run["head_sha"],"createdAt":run["created_at"]});
        let mut reports = Vec::new();
        if self.artifacts.iter().any(|a| a["workflow_run"]["id"] == id) {
            match self.download(id, &source) {
                Ok(found) => reports.extend(found),
                Err(error) => self.errors.push(format!("Artifact {id}: {error}")),
            }
        }
        // Supplement even a partially useful public artifact with its logs.
        // This prevents one valid workspace from hiding another failed scan.
        if self.private
            || !reports.iter().any(|r| r["available"] == true)
            || reports.iter().any(|r| r["available"] != true)
        {
            match self.logs(id, &source) {
                Ok(found) => reports.extend(found),
                Err(error) => self.errors.push(format!("Log {id}: {error}")),
            }
        }
        Ok(reports)
    }
    fn summary(&self, reports: &[Value]) -> Result<Value> {
        self.policy.execute(
            "fleet-dependency",
            &json!({"op":"summary","reports":reports}),
        )
    }
    fn try_groups(
        &mut self,
        groups: &[Vec<Value>],
        coverage: &str,
        latest: &Value,
        unavailable: &mut Option<Value>,
    ) -> Result<Option<Value>> {
        for group in groups {
            let Some(first) = group.first() else { continue };
            let mut reports = Vec::new();
            for run in group {
                reports.extend(self.read_run(run)?);
            }
            let summary = self.summary(&reports)?;
            if !summary["packages"].is_null() {
                return Ok(Some(combine(
                    json!({"coverage":coverage,"branch":first["head_branch"],"sha":first["head_sha"],"latestCandidateSha":latest}),
                    summary,
                )?));
            }
            if unavailable.is_none() && !reports.is_empty() {
                *unavailable = Some(combine(
                    json!({"coverage":"unavailable","branch":first["head_branch"],"sha":first["head_sha"],"latestCandidateSha":latest}),
                    summary,
                )?);
            }
        }
        Ok(None)
    }
    fn collect(&mut self, branch: &str) -> Result<Value> {
        let base = format!("repos/{}/actions", self.repo);
        let artifacts = github::get(&format!("{base}/artifacts?per_page=100"))?;
        self.artifacts = self.policy.execute(
            "fleet-dependency",
            &json!({"op":"artifacts","artifacts":artifacts["artifacts"]}),
        )?;
        let default = github::get(&format!(
            "{base}/runs?branch={}&per_page=30",
            github::encode(branch)
        ))?;
        let groups = self.groups(&default["workflow_runs"], &self.artifacts, Some(branch))?;
        let latest = groups
            .first()
            .and_then(|g| g.first())
            .map_or(Value::Null, |r| r["head_sha"].clone());
        let mut unavailable = None;
        if let Some(result) = self.try_groups(&groups, "default", &latest, &mut unavailable)? {
            return Ok(result);
        }
        let prs = github::get(&format!("{base}/runs?event=pull_request&per_page=30"))?;
        let prs: Vec<_> = prs["workflow_runs"]
            .as_array()
            .ok_or("Missing PR runs")?
            .iter()
            .filter(|r| r["head_branch"] != branch)
            .cloned()
            .collect();
        let artifacts: Vec<_> = self
            .artifacts
            .iter()
            .filter(|a| a["workflow_run"]["head_branch"] != branch)
            .cloned()
            .collect();
        let groups = self.groups(&json!(prs), &artifacts, None)?;
        if let Some(result) = self.try_groups(&groups, "pr", &latest, &mut unavailable)? {
            return Ok(result);
        }
        // Never aggregate available or unavailable workspace reports from
        // different source revisions as a current workspace graph.
        unavailable.map_or_else(
            || {
                combine(
                    json!({"coverage":"unavailable","latestCandidateSha":latest}),
                    self.summary(&[])?,
                )
            },
            Ok,
        )
    }
}
fn one(policy: &Policy, owner: &str, repo: &Value, output: &Path) -> Result<Value> {
    let name = github::string(repo, "name")?;
    let branch = github::string(&repo["defaultBranchRef"], "name")?;
    let mut collector = Collector {
        policy,
        repo: format!("{owner}/{name}"),
        output,
        private: repo["isPrivate"] == true,
        artifacts: Vec::new(),
        errors: Vec::new(),
    };
    let result = match collector.collect(branch) {
        Ok(value) => value,
        Err(error) => {
            collector.errors.push(error.to_string());
            combine(json!({"coverage":"unavailable"}), collector.summary(&[])?)?
        }
    };
    combine(
        json!({"repo":name,"defaultBranch":branch,"private":collector.private,"errors":collector.errors}),
        result,
    )
}
pub fn run(policy: &Policy, args: &[String]) -> Result<()> {
    let [owner, destination, names @ ..] = args else {
        return Err(
            "usage: ci-host fleet-dependency-report OWNER OUTPUT_DIRECTORY [REPOSITORY...]".into(),
        );
    };
    let output = PathBuf::from(destination);
    fs::create_dir_all(&output)?;
    let output = output.canonicalize()?;
    let repos: Vec<Value> = serde_json::from_str(&github::gh(
        &[
            "repo",
            "list",
            owner,
            "--limit",
            "1000",
            "--json",
            "name,defaultBranchRef,primaryLanguage,isArchived,isPrivate",
        ],
        90,
    )?)?;
    let repos: Vec<_> = repos
        .into_iter()
        .filter(|r| {
            r["isArchived"] == false
                && !r["defaultBranchRef"].is_null()
                && if names.is_empty() {
                    r["primaryLanguage"]["name"] == "Rust"
                } else {
                    names.iter().any(|n| r["name"] == *n)
                }
        })
        .collect();
    if names
        .iter()
        .any(|name| !repos.iter().any(|r| r["name"] == *name))
    {
        return Err("Requested repository missing from active inventory".into());
    }
    let mut results = github::map(&repos, 3, |repo| {
        one(policy, owner, repo, &output).map_err(|error| error.to_string())
    })?
    .into_iter()
    .collect::<std::result::Result<Vec<_>, _>>()?;
    results.sort_by(|a, b| a["repo"].as_str().cmp(&b["repo"].as_str()));
    let temp = Scratch::new(&output)?;
    let path = temp.0.join("reports.json");
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&path)?;
    serde_json::to_writer_pretty(&mut file, &results)?;
    writeln!(file)?;
    file.sync_all()?;
    fs::rename(path, output.join("reports.json"))?;
    let count = |coverage: &str| results.iter().filter(|r| r["coverage"] == coverage).count();
    println!(
        "{}",
        json!({"total":results.len(),"default":count("default"),"pr":count("pr"),"unavailable":count("unavailable")})
    );
    Ok(())
}
