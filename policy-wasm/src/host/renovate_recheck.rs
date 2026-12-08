//! Revalidate every failed check before requesting an expired-quarantine
//! rerun. The portable guest is the only eligibility decision-maker.
use super::{Policy, Result, fleet_scope, github, runner_io};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

struct Options {
    apply: bool,
    repo: Option<String>,
    max: usize,
    grace: i64,
}
impl Options {
    fn parse(args: &[String]) -> Result<Option<Self>> {
        let mut options = Self {
            apply: false,
            repo: None,
            max: 10,
            grace: 900_000,
        };
        for arg in args {
            if arg == "--apply" {
                options.apply = true;
            } else if arg == "--help" {
                println!(
                    "Usage: ci-host renovate-recheck [--apply] [--repo=OWNER/REPO] [--max=10] [--grace-minutes=15]"
                );
                return Ok(None);
            } else if let Some(repo) = arg.strip_prefix("--repo=") {
                fleet_scope::validate(repo, false)?;
                options.repo = Some(repo.into());
            } else if let Some(value) = arg.strip_prefix("--max=") {
                options.max = value.parse()?;
                if !(1..=100).contains(&options.max) {
                    return Err("max must be 1..100".into());
                }
            } else if let Some(value) = arg.strip_prefix("--grace-minutes=") {
                options.grace = value
                    .parse::<i64>()?
                    .checked_mul(60_000)
                    .filter(|v| *v >= 0)
                    .ok_or("Invalid grace interval")?;
            } else {
                return Err(format!("Unknown option {arg}").into());
            }
        }
        Ok(Some(options))
    }
}
#[derive(Default)]
struct Counts {
    actions: usize,
    candidates: usize,
    failures: usize,
}
struct Candidate {
    id: u64,
    run: u64,
    hold: Value,
}
struct Recheck<'a> {
    policy: &'a Policy,
    options: Options,
    now: i64,
    counts: Counts,
}
fn emit(kind: &str, mut fields: Value) {
    fields["type"] = json!(kind);
    println!("{fields}");
}
fn message(error: impl std::fmt::Display) -> String {
    error.to_string().chars().take(250).collect()
}
fn deadline(hold: &Value, grace: i64) -> Result<String> {
    runner_io::iso_time(
        hold["eligibleAt"]
            .as_i64()
            .ok_or("Missing quarantine deadline")?
            .checked_add(grace)
            .ok_or("Invalid quarantine deadline")?,
    )
}
impl Recheck<'_> {
    fn decide(&self, input: &Value) -> Result<Value> {
        self.policy.execute("renovate-recheck", input)
    }
    fn checks(&self, root: &str, head: &str) -> Result<Option<Vec<Value>>> {
        let checks = github::pages(
            &format!("{root}/commits/{head}/check-runs"),
            Some("check_runs"),
        )?;
        self.policy
            .execute("renovate-recheck", &json!({"op":"checks","checks":checks}))
    }
    fn job_reason(&self, job: &Value, head: &str) -> Result<Value> {
        self.decide(&json!({"op":"job","job":job,"pr_head":head}))
    }
    fn candidate(
        &mut self,
        root: &str,
        head: &str,
        repo: &str,
        pr: u64,
        check: &Value,
    ) -> Result<Option<Candidate>> {
        let id = github::id(check, "id")?;
        let endpoint = format!("{root}/actions/jobs/{id}");
        let job = github::get(&endpoint)?;
        let reason = self.job_reason(&job, head)?;
        if !reason.is_null() {
            emit(
                "skip",
                json!({"repo":repo,"pr":pr,"jobId":id,"reason":reason}),
            );
            return Ok(None);
        }
        let hold =
            self.decide(&json!({"op":"hold","log":github::logs(&format!("{endpoint}/logs"))?}))?;
        let reason=self.decide(&json!({"op":"eligibility","hold":hold,"now_ms":self.now,"grace_ms":self.options.grace}))?;
        self.counts.candidates += 1;
        if !reason.is_null() {
            let at = if hold["eligibleAt"].is_i64() {
                Some(deadline(&hold, self.options.grace)?)
            } else {
                None
            };
            emit(
                "skip",
                json!({"repo":repo,"pr":pr,"jobId":id,"reason":reason,"eligibleAt":at}),
            );
            return Ok(None);
        }
        Ok(Some(Candidate {
            id,
            run: github::id(&job, "run_id")?,
            hold,
        }))
    }
    fn live(root: &str, pr: u64, head: &str) -> Result<bool> {
        let current = github::get(&format!("{root}/pulls/{pr}"))?;
        Ok(current["state"] == "open"
            && current["head"]["sha"] == head
            && matches!(
                current["user"]["login"].as_str(),
                Some("renovate" | "renovate[bot]")
            ))
    }
    fn group_exact(root: &str, run: u64, group: &[&Candidate]) -> Result<bool> {
        if group.len() == 1 {
            return Ok(true);
        }
        let jobs = github::pages(
            &format!("{root}/actions/runs/{run}/jobs?filter=latest"),
            Some("jobs"),
        )?;
        // Rerun-failed-jobs also reruns failed jobs that did not appear in
        // the PR check list. Refuse unless its complete failed inventory
        // matches the verified quarantine candidates exactly.
        let failed: BTreeSet<_> = jobs
            .iter()
            .filter(|j| {
                !matches!(
                    j["conclusion"].as_str(),
                    Some("success" | "skipped" | "neutral")
                )
            })
            .map(|j| github::id(j, "id"))
            .collect::<Result<_>>()?;
        Ok(
            failed == group.iter().map(|candidate| candidate.id).collect()
                && jobs.iter().all(|job| job["status"] == "completed"),
        )
    }
    fn inspect(&mut self, repo: &str, pr: &Value) -> Result<()> {
        let root = format!("repos/{repo}");
        let number = github::id(pr, "number")?;
        let head = github::string(&pr["head"], "sha")?;
        let Some(checks) = self.checks(&root, head)? else {
            return Ok(());
        };
        let mut candidates = Vec::new();
        for check in &checks {
            let Some(candidate) = self.candidate(&root, head, repo, number, check)? else {
                return Ok(());
            };
            candidates.push(candidate);
        }
        if !Self::live(&root, number, head)? {
            return Ok(());
        }
        let Some(current) = self.checks(&root, head)? else {
            return Ok(());
        };
        let original: BTreeSet<_> = checks
            .iter()
            .map(|c| github::id(c, "id"))
            .collect::<Result<_>>()?;
        let current: BTreeSet<_> = current
            .iter()
            .map(|c| github::id(c, "id"))
            .collect::<Result<_>>()?;
        if original != current {
            return Ok(());
        }
        for candidate in &candidates {
            if !self
                .job_reason(
                    &github::get(&format!("{root}/actions/jobs/{}", candidate.id))?,
                    head,
                )?
                .is_null()
            {
                return Ok(());
            }
        }
        let mut groups = BTreeMap::<u64, Vec<&Candidate>>::new();
        for candidate in &candidates {
            groups.entry(candidate.run).or_default().push(candidate);
        }
        // Check the whole set before the first mutation. Do not silently
        // widen a verified job rerun to an unverified workflow failure.
        for (&run, group) in &groups {
            if !Self::group_exact(&root, run, group)? {
                emit(
                    "skip",
                    json!({"repo":repo,"pr":number,"runId":run,"reason":"unverified-workflow-failure"}),
                );
                return Ok(());
            }
        }
        for (run, group) in groups {
            if self.counts.actions >= self.options.max || !Self::live(&root, number, head)? {
                break;
            }
            if !Self::group_exact(&root, run, &group)? {
                break;
            }
            let job_ids: Vec<_> = group.iter().map(|c| c.id).collect();
            let at = group
                .iter()
                .filter_map(|c| c.hold["eligibleAt"].as_i64())
                .max()
                .ok_or("Missing eligible deadline")?;
            let at = runner_io::iso_time(
                at.checked_add(self.options.grace)
                    .ok_or("Invalid deadline")?,
            )?;
            let mut crates = BTreeSet::new();
            for candidate in &group {
                for blocker in candidate.hold["blockers"]
                    .as_array()
                    .ok_or("Missing quarantine blockers")?
                {
                    crates.insert(format!(
                        "{} {}",
                        github::string(blocker, "name")?,
                        github::string(blocker, "version")?
                    ));
                }
            }
            let job = *job_ids.first().ok_or("Missing job ID")?;
            let payload = json!({"repo":repo,"pr":number,"jobId":job,"jobIds":job_ids,"head":head,"runId":run,"blockingCrates":crates,"eligibleAt":at});
            if self.options.apply {
                let endpoint = if job_ids.len() == 1 {
                    format!("{root}/actions/jobs/{job}/rerun")
                } else {
                    format!("{root}/actions/runs/{run}/rerun-failed-jobs")
                };
                github::mutate(&endpoint, "POST", None)?;
                emit("rerun", payload);
            } else {
                emit("dry-run", payload);
            }
            self.counts.actions += 1;
        }
        Ok(())
    }
    fn repository(&mut self, repo: &str) {
        let prs = match github::pages(&format!("repos/{repo}/pulls?state=open"), None) {
            Ok(prs) => prs,
            Err(error) => {
                self.counts.failures += 1;
                emit(
                    "api-error",
                    json!({"repo":repo,"stage":"pulls","message":message(error)}),
                );
                return;
            }
        };
        for pr in prs.iter().filter(|p| {
            matches!(
                p["user"]["login"].as_str(),
                Some("renovate" | "renovate[bot]")
            )
        }) {
            if self.counts.actions >= self.options.max {
                break;
            }
            if let Err(error) = self.inspect(repo, pr) {
                self.counts.failures += 1;
                emit(
                    "api-error",
                    json!({"repo":repo,"pr":pr["number"],"stage":"recheck","message":message(error)}),
                );
            }
        }
    }
}
pub fn run(policy: &Policy, args: &[String]) -> Result<u8> {
    let Some(options) = Options::parse(args)? else {
        return Ok(0);
    };
    let repos = if let Some(repo) = &options.repo {
        vec![repo.clone()]
    } else {
        fleet_scope::installation()?
    };
    let mut recheck = Recheck {
        policy,
        options,
        now: runner_io::now_ms()?,
        counts: Counts::default(),
    };
    for repo in &repos {
        recheck.repository(repo);
        if recheck.counts.actions >= recheck.options.max {
            break;
        }
    }
    let counts = &recheck.counts;
    emit(
        "summary",
        json!({"repos":repos.len(),"candidates":counts.candidates,"actions":counts.actions,"failures":counts.failures,"apply":recheck.options.apply}),
    );
    Ok(u8::from(counts.failures != 0))
}
