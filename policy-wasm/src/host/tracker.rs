//! Git and GitHub API transport for exact-revision upstream tracking.
use super::{Policy, Result, checked, command};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    fs::OpenOptions,
    io::Write,
    time::{SystemTime, UNIX_EPOCH},
};

const CHECKPOINT: &str = ".github/upstream-reconciliation/reviewed-source-sha";
const STATE_REF: &str = "refs/heads/automation/upstream-observations";
const ARCHIVE: &str = "refs/tags/fork-history/";
const BOT_NAME: &str = "user.name=github-actions[bot]";
const BOT_EMAIL: &str = "user.email=41898282+github-actions[bot]@users.noreply.github.com";

pub fn sha(value: &str) -> bool {
    value.len() == 40
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn require(condition: bool, message: impl Into<String>) -> Result<()> {
    if condition {
        Ok(())
    } else {
        Err(message.into().into())
    }
}
fn git<I, S>(args: I) -> Result<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    Ok(checked("git", command("git", args, None)?)?
        .trim()
        .to_owned())
}
fn git_input(args: &[&str], input: &[u8]) -> Result<String> {
    Ok(checked("git", command("git", args, Some(input))?)?
        .trim()
        .to_owned())
}
fn gh(args: &[&str]) -> Result<String> {
    checked("gh", command("gh", args, None)?)
}
fn names(args: &[&str]) -> Result<Vec<String>> {
    Ok(checked("git", command("git", args, None)?)?
        .split('\0')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect())
}
fn lines(value: &str) -> Vec<String> {
    value
        .lines()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}
fn git_status(args: &[&str], permitted: &[i32]) -> Result<bool> {
    let output = command("git", args, None)?;
    if output.status.success() {
        return Ok(true);
    }
    if output
        .status
        .code()
        .is_some_and(|code| permitted.contains(&code))
    {
        return Ok(false);
    }
    checked("git", output)?;
    Err("unreachable Git status".into())
}
fn ancestor(a: &str, b: &str) -> Result<bool> {
    git_status(&["merge-base", "--is-ancestor", a, b], &[1])
}
fn exists(commit: &str) -> Result<bool> {
    git_status(
        &["cat-file", "-e", &format!("{commit}^{{commit}}")],
        &[1, 128],
    )
}
fn reachable(a: &str, b: &str) -> Result<bool> {
    Ok(exists(a)? && ancestor(a, b)?)
}
fn repo_url(repo: &str) -> Result<String> {
    let parts: Vec<_> = repo.split('/').collect();
    require(
        parts.len() == 2
            && parts.iter().all(|p| {
                !p.is_empty()
                    && p.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
            }),
        "Invalid repository",
    )?;
    Ok(format!("https://github.com/{repo}.git"))
}
fn branch_ref(branch: &str) -> Result<String> {
    let reference = format!("refs/heads/{branch}");
    git(["check-ref-format", &reference])?;
    Ok(reference)
}
fn now() -> Result<u64> {
    Ok(u64::try_from(
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis(),
    )?)
}
fn output(key: &str, value: &str) -> Result<()> {
    require(!value.contains(['\n', '\r']), "Invalid workflow output")?;
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(env::var_os("GITHUB_OUTPUT").ok_or("Missing GITHUB_OUTPUT")?)?;
    writeln!(file, "{key}={value}")?;
    Ok(())
}
fn str_field<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value[key]
        .as_str()
        .ok_or_else(|| format!("Missing {key}").into())
}
fn tree(reference: &str) -> Result<String> {
    git(["rev-parse", &format!("{reference}^{{tree}}")])
}
fn commit_list(base: &str, head: &str) -> Result<Vec<String>> {
    Ok(lines(&git([
        "rev-list",
        "--reverse",
        "--topo-order",
        "--no-merges",
        head,
        &format!("^{base}"),
    ])?))
}
fn commit_changed(args: &[&str]) -> Result<()> {
    if git(["write-tree"])? != tree("HEAD")? {
        let mut command = vec!["commit"];
        command.extend(args);
        git(command)?;
    }
    Ok(())
}
fn restore(reference: &str, paths: &BTreeSet<String>) -> Result<()> {
    let mut present = Vec::new();
    let mut absent = Vec::new();
    for path in paths {
        if git(["--literal-pathspecs", "ls-tree", reference, "--", path])?.is_empty() {
            absent.push(path.as_str());
        } else {
            present.push(path.as_str());
        }
    }
    if !absent.is_empty() {
        let mut args = vec!["--literal-pathspecs", "rm", "-f", "--ignore-unmatch", "--"];
        args.extend(absent);
        git(args)?;
    }
    if !present.is_empty() {
        let source = format!("--source={reference}");
        let mut args = vec![
            "--literal-pathspecs",
            "restore",
            &source,
            "--staged",
            "--worktree",
            "--",
        ];
        args.extend(present);
        git(args)?;
    }
    Ok(())
}
fn changed(left: &str, right: &str) -> Result<Vec<String>> {
    names(&["diff", "--no-renames", "--name-only", "-z", left, right])
}
fn ci_paths(policy: &Policy, paths: &[String]) -> Result<BTreeSet<String>> {
    policy.execute("upstream-ci-paths", &json!(paths))
}
fn changed_ci(policy: &Policy, left: &str, right: &str) -> Result<BTreeSet<String>> {
    ci_paths(policy, &changed(left, right)?)
}
fn regular_entry(record: &str, path: &str, index: bool) -> bool {
    let Some((header, name)) = record.split_once('\t') else {
        return false;
    };
    let parts: Vec<_> = header.split(' ').collect();
    name == path
        && parts.len() == 3
        && matches!(parts[0], "100644" | "100755")
        && if index {
            sha(parts[1]) && parts[2] == "0"
        } else {
            parts[1] == "blob" && sha(parts[2])
        }
}
fn generated_paths(policy: &Policy, input: &str, reference: &str) -> Result<BTreeSet<String>> {
    let paths: BTreeSet<String> = policy.execute("upstream-generated-paths", &json!(input))?;
    for path in &paths {
        require(
            regular_entry(&git(["ls-tree", reference, "--", path])?, path, false),
            format!("Generated path must be an existing regular tracked file: {path}"),
        )?;
    }
    Ok(paths)
}
fn require_only(allowed: &BTreeSet<String>, actual: Vec<String>) -> Result<()> {
    let extra: Vec<_> = actual
        .into_iter()
        .filter(|p| !allowed.contains(p))
        .collect();
    require(
        extra.is_empty(),
        format!("Generation changed unlisted files: {}", extra.join(", ")),
    )
}
fn verify_generated(policy: &Policy, source: &str, head: &str, input: &str) -> Result<()> {
    require(sha(source) && sha(head), "Invalid generation revision")?;
    let paths = generated_paths(policy, input, source)?;
    require(
        head == source
            || git(["rev-list", "--parents", "-n", "1", head])? == format!("{head} {source}"),
        "Generation must be exactly one child of the prepared candidate",
    )?;
    require_only(&paths, changed(source, head)?)?;
    generated_paths(policy, input, head)?;
    Ok(())
}
fn generate(policy: &Policy, source: &str, base: &str, input: &str, bundle: &str) -> Result<()> {
    require(
        sha(source) && sha(base) && git(["rev-parse", "HEAD"])? == source,
        "Generator changed the prepared revision",
    )?;
    let paths = generated_paths(policy, input, source)?;
    require(!paths.is_empty(), "No generated files configured")?;
    require_only(
        &paths,
        names(&["diff", "--no-renames", "--name-only", "-z", "HEAD"])?,
    )?;
    let mut add = vec!["add", "--"];
    add.extend(paths.iter().map(String::as_str));
    git(add)?;
    require_only(
        &paths,
        names(&[
            "diff",
            "--cached",
            "--no-renames",
            "--name-only",
            "-z",
            "HEAD",
        ])?,
    )?;
    for path in &paths {
        require(
            regular_entry(&git(["ls-files", "--stage", "--", path])?, path, true),
            format!("Generator removed or changed the type of artifact: {path}"),
        )?;
    }
    git(["diff", "--cached", "--check"])?;
    if git(["write-tree"])? != tree("HEAD")? {
        git([
            "-c",
            BOT_NAME,
            "-c",
            BOT_EMAIL,
            "commit",
            "-m",
            "Regenerate fork build artifacts",
        ])?;
    }
    let head = git(["rev-parse", "HEAD"])?;
    verify_generated(policy, source, &head, input)?;
    git(["diff", "--exit-code", "HEAD", "--"])?;
    git(["bundle", "create", bundle, "HEAD", &format!("^{base}")])?;
    output("head", &head)
}
fn archive_ref(base: &str, upstream: &str) -> Result<String> {
    require(sha(base) && sha(upstream), "Invalid fork history revision")?;
    Ok(format!("{ARCHIVE}{base}/{upstream}"))
}
fn prior_anchor(base: &str) -> Result<Option<String>> {
    let mut candidates = BTreeSet::new();
    for line in git(["ls-remote", "--refs", "origin", &format!("{ARCHIVE}*")])?.lines() {
        let (target, reference) = line.split_once('\t').ok_or("Invalid archive record")?;
        let (old, upstream) = reference
            .strip_prefix(ARCHIVE)
            .and_then(|s| s.split_once('/'))
            .ok_or("Invalid archive ref")?;
        require(
            archive_ref(old, upstream)? == reference && target == old,
            format!("Invalid immutable fork-history ref: {line}"),
        )?;
        if reachable(upstream, base)? {
            candidates.insert(upstream.to_owned());
        }
    }
    let mut maximal: Vec<String> = Vec::new();
    'candidate: for candidate in candidates {
        for other in &maximal {
            if ancestor(&candidate, other)? {
                continue 'candidate;
            }
        }
        let mut next = Vec::new();
        for other in maximal {
            if !ancestor(&other, &candidate)? {
                next.push(other);
            }
        }
        next.push(candidate);
        maximal = next;
    }
    require(
        maximal.len() <= 1,
        "Ambiguous previously integrated upstream ancestry",
    )?;
    Ok(maximal.pop())
}
struct Replay<'a> {
    policy: &'a Policy,
    generated: &'a BTreeSet<String>,
    preserve: bool,
    checkpoint: bool,
}
impl Replay<'_> {
    fn run(&self, commits: &[String], destination: &str, historical: bool) -> Result<()> {
        git(["checkout", "--detach", destination])?;
        for commit in commits {
            let pick = command("git", ["cherry-pick", "--no-commit", commit], None)?;
            let failed = !pick.status.success();
            let conflicts = names(&[
                "diff",
                "--no-renames",
                "--name-only",
                "--diff-filter=U",
                "-z",
            ])?;
            if failed {
                let permitted = if self.preserve && !historical && !conflicts.is_empty() {
                    ci_paths(self.policy, &conflicts)?
                } else {
                    BTreeSet::new()
                };
                require(
                    !conflicts.is_empty()
                        && conflicts.iter().all(|path| {
                            historical
                                || self.generated.contains(path)
                                || permitted.contains(path)
                                || (self.checkpoint && path == CHECKPOINT)
                        }),
                    format!(
                        "Cannot replay fork commit {commit}: {}; {}{}",
                        conflicts.join(", "),
                        String::from_utf8_lossy(&pick.stdout),
                        String::from_utf8_lossy(&pick.stderr)
                    ),
                )?;
            }
            let changed = names(&[
                "diff",
                "--cached",
                "--no-renames",
                "--name-only",
                "-z",
                "HEAD",
            ])?;
            let discarded =
                conflicts
                    .into_iter()
                    .chain(changed.into_iter().filter(|p| {
                        self.generated.contains(p) || (self.checkpoint && p == CHECKPOINT)
                    }))
                    .collect();
            restore("HEAD", &discarded)?;
            require(
                git(["ls-files", "--unmerged"])?.is_empty(),
                "Unresolved fork patch conflict",
            )?;
            git(["diff", "--exit-code"])?;
            commit_changed(&["-C", commit])?;
            if failed {
                git(["cherry-pick", "--quit"])?;
            }
        }
        Ok(())
    }
}
fn normalized_patches(
    replay: &Replay<'_>,
    base: &str,
    divergence: &str,
    checkpoint: Option<&str>,
) -> Result<(String, Vec<String>)> {
    let anchor = checkpoint.unwrap_or(divergence);
    let mut patch_head = base.to_owned();
    let mut patches = commit_list(divergence, base)?;
    if checkpoint.is_some()
        || !git(["rev-list", "--merges", base, &format!("^{divergence}")])?.is_empty()
    {
        if let Some(checkpoint) = checkpoint {
            let reviewed = git([
                "log",
                "--first-parent",
                "--full-history",
                "-1",
                "--format=%H",
                base,
                "--",
                CHECKPOINT,
            ])?;
            require(
                sha(&reviewed) && git(["show", &format!("{reviewed}:{CHECKPOINT}")])? == checkpoint,
                "Cannot identify reviewed checkpoint tree",
            )?;
            git(["checkout", "--detach", anchor])?;
            git(["read-tree", "--reset", "-u", &reviewed])?;
            git(["rm", "-f", "--", CHECKPOINT])?;
            commit_changed(&[
                "-m",
                "Project reviewed source checkpoint onto upstream anchor",
            ])?;
            replay.run(
                &commit_list(&reviewed, base)?,
                &git(["rev-parse", "HEAD"])?,
                true,
            )?;
        } else {
            replay.run(&patches, anchor, true)?;
        }
        git(["read-tree", "--reset", "-u", base])?;
        if checkpoint.is_some() {
            git(["rm", "-f", "--", CHECKPOINT])?;
        }
        commit_changed(&["-m", "Preserve reviewed historical integration resolutions"])?;
        require(
            git_status(
                &[
                    "diff",
                    "--quiet",
                    base,
                    "HEAD",
                    "--",
                    ".",
                    &format!(":(exclude){CHECKPOINT}"),
                ],
                &[1],
            )?,
            "Historical normalization changed the reviewed fork tree",
        )?;
        patch_head = git(["rev-parse", "HEAD"])?;
        patches = commit_list(anchor, &patch_head)?;
    }
    Ok((patch_head, patches))
}
fn reviewed_anchor(base: &str, upstream: &str) -> Result<(String, Option<String>)> {
    let mut divergence = git(["merge-base", "--all", base, upstream])?;
    require(sha(&divergence), "Ambiguous fork divergence")?;
    if let Some(recorded) = prior_anchor(base)?
        && !ancestor(&recorded, &divergence)?
    {
        require(
            ancestor(&divergence, &recorded)?,
            "Ambiguous fork divergence after upstream history rewrite",
        )?;
        divergence = recorded;
    }
    let checkpoint = if git(["ls-tree", base, "--", CHECKPOINT])?.is_empty() {
        None
    } else {
        Some(git(["show", &format!("{base}:{CHECKPOINT}")])?)
    };
    if let Some(checkpoint) = &checkpoint {
        require(
            sha(checkpoint)
                && ancestor(&divergence, checkpoint)?
                && ancestor(checkpoint, upstream)?,
            "Invalid reviewed-source checkpoint",
        )?;
    }
    Ok((divergence, checkpoint))
}
fn prepare(policy: &Policy, args: &[String]) -> Result<()> {
    let [repository, branch, upstream, base, mode, bundle, rest @ ..] = args else {
        return Err("Invalid prepare arguments".into());
    };
    require(
        rest.len() <= 1
            && sha(upstream)
            && sha(base)
            && matches!(mode.as_str(), "reject" | "preserve"),
        "Invalid candidate input",
    )?;
    let generated_input = rest.first().map_or("", String::as_str);
    let remote = repo_url(repository)?;
    let reference = branch_ref(branch)?;
    require(git(["rev-parse", "HEAD"])? == *base, "Fork base changed")?;
    git(["fetch", "--no-tags", &remote, &reference])?;
    require(
        ancestor(upstream, "FETCH_HEAD")?,
        "Selected upstream no longer belongs to branch",
    )?;
    git(["config", "user.name", "github-actions[bot]"])?;
    git([
        "config",
        "user.email",
        "41898282+github-actions[bot]@users.noreply.github.com",
    ])?;
    let generated = generated_paths(policy, generated_input, base)?;
    let (divergence, checkpoint) = reviewed_anchor(base, upstream)?;
    let anchor = checkpoint.as_deref().unwrap_or(&divergence);
    require(
        git(["ls-tree", upstream, "--", CHECKPOINT])?.is_empty(),
        "Upstream cannot provide the fork-owned reviewed-source checkpoint",
    )?;
    let drift = changed_ci(policy, anchor, upstream)?;
    output("ci_drift", if drift.is_empty() { "false" } else { "true" })?;
    require(
        mode != "reject" || drift.is_empty(),
        format!("Upstream CI changes require manual reconciliation: {drift:?}"),
    )?;
    let replay = Replay {
        policy,
        generated: &generated,
        preserve: mode == "preserve",
        checkpoint: checkpoint.is_some(),
    };
    let (patch_head, mut patches) =
        normalized_patches(&replay, base, &divergence, checkpoint.as_deref())?;
    let absorbed: BTreeSet<_> = git(["cherry", upstream, &patch_head, anchor])?
        .lines()
        .filter_map(|s| s.strip_prefix("- ").map(str::to_owned))
        .collect();
    patches.retain(|p| !absorbed.contains(p));
    replay.run(&patches, upstream, false)?;
    let ci_changes = changed_ci(policy, base, "HEAD")?;
    if !ci_changes.is_empty() {
        require(mode == "preserve", "Candidate changes reviewed CI files")?;
        restore(base, &ci_changes)?;
        commit_changed(&["-m", "Retain reviewed downstream CI"])?;
    }
    let mut missing = BTreeSet::new();
    for path in &generated {
        if git(["--literal-pathspecs", "ls-tree", "HEAD", "--", path])?.is_empty() {
            missing.insert(path.clone());
        }
    }
    restore(base, &missing)?;
    commit_changed(&["-m", "Seed fork-specific generated artifacts"])?;
    generated_paths(policy, generated_input, "HEAD")?;
    require(
        changed_ci(policy, base, "HEAD")?.is_empty(),
        "Candidate changes reviewed CI files",
    )?;
    require(
        ancestor(upstream, "HEAD")?,
        "Candidate lacks upstream ancestry",
    )?;
    git(["diff", "--check", upstream, "HEAD"])?;
    let head = git(["rev-parse", "HEAD"])?;
    output("head", &head)?;
    output("changed", if head == *base { "false" } else { "true" })?;
    if head != *base {
        git(["bundle", "create", bundle, "HEAD", &format!("^{base}")])?;
    }
    Ok(())
}
fn publish(policy: &Policy, args: &[String]) -> Result<()> {
    let [target, base, head, upstream, bundle, rest @ ..] = args else {
        return Err("Invalid publication arguments".into());
    };
    require(
        matches!(rest.len(), 0 | 2) && sha(base) && sha(head) && sha(upstream),
        "Invalid publication input",
    )?;
    let reference = branch_ref(target)?;
    require(git(["rev-parse", "HEAD"])? == *base, "Fork base changed")?;
    git(["fetch", "--no-tags", bundle, "HEAD"])?;
    require(
        git(["rev-parse", "FETCH_HEAD"])? == *head,
        "Candidate differs from validated revision",
    )?;
    require(
        ancestor(upstream, head)?,
        "Candidate lacks upstream ancestry",
    )?;
    let drift = changed_ci(policy, base, head)?;
    require(
        drift.is_empty(),
        format!("Validated candidate changes reviewed CI: {drift:?}"),
    )?;
    if let [source, generated] = rest {
        verify_generated(policy, source, head, generated)?;
    }
    let archive = archive_ref(base, upstream)?;
    let remote = git(["ls-remote", "--refs", "origin", &archive])?;
    require(
        remote.is_empty() || remote == format!("{base}\t{archive}"),
        "Fork history archive points elsewhere",
    )?;
    git([
        "push",
        "--atomic",
        &format!("--force-with-lease={reference}:{base}"),
        &format!(
            "--force-with-lease={archive}:{}",
            if remote.is_empty() { "" } else { base }
        ),
        "origin",
        &format!("{base}:{archive}"),
        &format!("{head}:{reference}"),
    ])?;
    Ok(())
}
fn release_inventory(repository: &str) -> Result<Vec<Value>> {
    let endpoint = format!("repos/{repository}/releases?per_page=100");
    let pages: Vec<Vec<Value>> =
        serde_json::from_str(&gh(&["api", "--paginate", "--slurp", &endpoint])?)?;
    Ok(pages.into_iter().flatten().collect())
}
fn releases(policy: &Policy, repository: &str, prefix: &str) -> Result<Vec<String>> {
    policy.execute(
        "upstream-releases",
        &json!({"prefix":prefix,"now":now()?,"releases":release_inventory(repository)?}),
    )
}
fn remote_tags(remote: &str, tags: &BTreeSet<String>) -> Result<BTreeMap<String, String>> {
    if tags.is_empty() {
        return Ok(BTreeMap::new());
    }
    let mut args = vec![
        "ls-remote".to_owned(),
        "--tags".to_owned(),
        remote.to_owned(),
    ];
    for tag in tags {
        args.push(format!("refs/tags/{tag}"));
        args.push(format!("refs/tags/{tag}^{{}}"));
    }
    let mut refs = BTreeMap::new();
    for line in git(args)?.lines() {
        let (commit, reference) = line.split_once('\t').ok_or("Invalid remote tag record")?;
        require(sha(commit), "Invalid remote tag object")?;
        refs.insert(reference.to_owned(), commit.to_owned());
    }
    Ok(tags
        .iter()
        .filter_map(|tag| {
            let reference = format!("refs/tags/{tag}");
            refs.get(&format!("{reference}^{{}}"))
                .or_else(|| refs.get(&reference))
                .map(|commit| (tag.clone(), commit.clone()))
        })
        .collect())
}
fn load_state() -> Result<(Value, Option<String>)> {
    let remote = git(["ls-remote", "--refs", "origin", STATE_REF])?;
    if remote.is_empty() {
        return Ok((Value::Null, None));
    }
    let (parent, reference) = remote
        .split_once('\t')
        .ok_or("Invalid observation state ref")?;
    require(
        sha(parent) && reference == STATE_REF,
        "Invalid observation state ref",
    )?;
    git(["fetch", "--no-tags", "origin", STATE_REF])?;
    require(
        git(["rev-parse", "FETCH_HEAD"])? == parent,
        "Observation state changed during fetch",
    )?;
    Ok((
        serde_json::from_str(&git(["show", &format!("{parent}:observations.json")])?)?,
        Some(parent.to_owned()),
    ))
}
fn save_state(state: &Value, parent: Option<&str>) -> Result<String> {
    let blob = git_input(
        &["hash-object", "-w", "--stdin"],
        &serde_json::to_vec_pretty(state)?,
    )?;
    let tree = git_input(
        &["mktree"],
        format!("100644 blob {blob}\tobservations.json\n").as_bytes(),
    )?;
    let mut args = vec!["-c", BOT_NAME, "-c", BOT_EMAIL, "commit-tree", &tree];
    if let Some(parent) = parent {
        args.extend(["-p", parent]);
    }
    args.extend(["-m", "Record upstream observation"]);
    let commit = git(args)?;
    git(["push", "origin", &format!("{commit}:{STATE_REF}")])?;
    Ok(commit)
}
fn attempt() -> Result<Value> {
    let id = env::var("GITHUB_RUN_ID").unwrap_or_default();
    let attempt = env::var("GITHUB_RUN_ATTEMPT").unwrap_or_default();
    if id.is_empty() && attempt.is_empty() && env::var("GITHUB_ACTIONS").as_deref() != Ok("true") {
        return Ok(Value::Null);
    }
    let id: u64 = id.parse()?;
    let attempt: u64 = attempt.parse()?;
    require(
        id > 0 && attempt > 0,
        "Invalid Actions observation attempt identity",
    )?;
    Ok(json!({"id":id,"attempt":attempt}))
}
fn observe(policy: &Policy, args: &[String]) -> Result<()> {
    let [repository, branch, rest @ ..] = args else {
        return Err("Expected upstream repository and branch".into());
    };
    require(rest.len() <= 1, "Invalid observation arguments")?;
    let prefix = rest.first().map_or("", String::as_str);
    let remote = repo_url(repository)?;
    let reference = branch_ref(branch)?;
    let source = if prefix.is_empty() {
        format!("{repository}:{branch}")
    } else {
        format!("{repository}:{branch}:releases:{prefix}")
    };
    let (previous, parent) = load_state()?;
    let attempt_run = attempt()?;
    let base = git(["rev-parse", "HEAD"])?;
    output("base", &base)?;
    let claim: Value = policy.execute(
        "upstream-claim",
        &json!({"previous":previous,"source":source,"now":now()?,"attempt":attempt_run}),
    )?;
    if claim["skipped"] == true {
        output("status", "already-run")?;
        println!("Upstream already observed today (UTC).");
        return Ok(());
    }
    let attempt_commit = save_state(&claim["state"], parent.as_deref())?;
    git(["fetch", "--no-tags", &remote, &reference])?;
    let branch_tip = git(["rev-parse", "FETCH_HEAD"])?;
    let mut tip = branch_tip.clone();
    let mut release_tag = None;
    let mut tags = BTreeMap::new();
    let prior = if previous["source"] == source {
        previous["observations"]
            .as_array()
            .ok_or("Invalid observations")?
            .as_slice()
    } else {
        &[]
    };
    if !prefix.is_empty() {
        let published = releases(policy, repository, prefix)?;
        let tag = published
            .first()
            .ok_or("No stable matching upstream release")?
            .clone();
        git(["fetch", "--no-tags", &remote, &format!("refs/tags/{tag}")])?;
        tip = git(["rev-parse", concat!("FETCH_HEAD^", "{", "commit", "}")])?;
        require(
            ancestor(&tip, &branch_tip)?,
            "Upstream release is not on configured branch",
        )?;
        let mut observed: BTreeSet<_> = prior
            .iter()
            .filter_map(|v| v["releaseTag"].as_str())
            .filter(|t| published.iter().any(|p| p == t))
            .map(str::to_owned)
            .collect();
        observed.insert(tag.clone());
        tags = remote_tags(&remote, &observed)?;
        require(
            tags.get(&tag) == Some(&tip),
            "Upstream release moved during observation",
        )?;
        release_tag = Some(tag);
    }
    output("tip", &tip)?;
    let mut retained = Vec::new();
    for item in prior {
        let commit = str_field(item, "sha")?;
        let tag_valid = prefix.is_empty()
            || item["releaseTag"]
                .as_str()
                .and_then(|t| tags.get(t))
                .is_some_and(|c| c == commit);
        if tag_valid && reachable(commit, &tip)? {
            retained.push(item.clone());
        }
    }
    let result:Value=policy.execute("upstream-observation",&json!({"previous":previous,"source":source,"now":now()?,"attempt":attempt_run,"tip":tip,"release_tag":release_tag,"retained":retained}))?;
    require(
        result["skipped"] == false,
        "Observation crossed invalid time boundary",
    )?;
    save_state(&result["state"], Some(&attempt_commit))?;
    report_observation(&base, &tip, prefix, &result)
}
fn report_observation(base: &str, tip: &str, prefix: &str, result: &Value) -> Result<()> {
    let reviewed = if git(["ls-tree", "-r", "--name-only", base, CHECKPOINT])?.is_empty() {
        None
    } else {
        let commit = git(["show", &format!("{base}:{CHECKPOINT}")])?;
        require(
            sha(&commit) && reachable(&commit, tip)?,
            "Reviewed source checkpoint no longer belongs to upstream history",
        )?;
        Some(commit)
    };
    let accepted = |commit: &str| -> Result<bool> {
        Ok(ancestor(commit, base)?
            || match &reviewed {
                Some(r) => ancestor(commit, r)?,
                None => false,
            })
    };
    if prefix.is_empty() && accepted(tip)? {
        output("upstream", tip)?;
        return output("status", "current");
    }
    let Some(eligible) = result["eligible"].as_str() else {
        println!("No observed upstream snapshot has aged for 72 hours.");
        return output("status", "quarantined");
    };
    output("upstream", eligible)?;
    if !prefix.is_empty() {
        let tag = str_field(result, "eligibleTag")?;
        let version = tag
            .strip_prefix(prefix)
            .ok_or("Invalid eligible release tag")?;
        output("release_tag", tag)?;
        output("downstream_tag", &format!("v{version}"))?;
    }
    output(
        "status",
        if accepted(eligible)? {
            if prefix.is_empty() {
                "quarantined"
            } else {
                "current"
            }
        } else {
            "ready"
        },
    )?;
    println!("Upstream tip {tip}; eligible snapshot {eligible}");
    Ok(())
}
fn release(policy: &Policy, args: &[String]) -> Result<()> {
    let [
        mode,
        repository,
        upstream_repo,
        prefix,
        upstream_tag,
        upstream,
        head,
        target,
    ] = args
    else {
        return Err("Invalid release publication input".into());
    };
    require(
        mode == "publish" && sha(upstream) && sha(head),
        "Invalid release publication input",
    )?;
    repo_url(repository)?;
    let remote = repo_url(upstream_repo)?;
    let reference = branch_ref(target)?;
    require(
        releases(policy, upstream_repo, prefix)?.contains(upstream_tag),
        "Upstream release no longer stable",
    )?;
    let version = upstream_tag
        .strip_prefix(prefix)
        .ok_or("Invalid upstream release tag")?;
    let tag = format!("v{version}");
    require(
        remote_tags(&remote, &BTreeSet::from([upstream_tag.clone()]))?.get(upstream_tag)
            == Some(upstream),
        "Upstream release or tag changed during validation",
    )?;
    git(["fetch", "--no-tags", "origin", &reference])?;
    require(
        git(["rev-parse", "FETCH_HEAD"])? == *head,
        "Validated fork head changed before release",
    )?;
    require(
        ancestor(upstream, head)?,
        "Validated release lacks upstream ancestry",
    )?;
    if let Some(existing) = remote_tags("origin", &BTreeSet::from([tag.clone()]))?.get(&tag) {
        require(
            existing == head,
            format!("Refusing to move existing release tag {tag}"),
        )?;
    } else {
        git(["push", "origin", &format!("{head}:refs/tags/{tag}")])?;
    }
    if let Some(existing) = release_inventory(repository)?
        .into_iter()
        .find(|r| r["tag_name"] == tag)
    {
        require(
            existing["draft"] == false && existing["prerelease"] == false,
            "Existing release is not stable",
        )?;
        println!("Stable release already exists: {tag}");
        return Ok(());
    }
    gh(&[
        "release",
        "create",
        &tag,
        "--repo",
        repository,
        "--verify-tag",
        "--title",
        &tag,
        "--notes",
        &format!(
            "Validated downstream build of {upstream_repo}@{upstream_tag} ({upstream}). Fork revision: {head}."
        ),
    ])?;
    Ok(())
}
pub fn run(policy: &Policy, operation: &str, args: &[String]) -> Result<()> {
    match (operation, args) {
        ("detect-cargo", []) => {
            let files = names(&["ls-files", "-z"])?;
            let found = files
                .iter()
                .any(|name| name == "Cargo.toml" || name.ends_with("/Cargo.toml"));
            output("rust", if found { "true" } else { "false" })
        }
        ("outcome", []) => {
            let input: Value = serde_json::from_reader(std::io::stdin().lock())?;
            let outcome: Value = policy.execute("upstream-outcome", &input)?;
            println!("{}", serde_json::to_string(&outcome)?);
            Ok(())
        }
        ("prepare", _) => prepare(policy, args),
        ("publish", _) => publish(policy, args),
        ("observe", _) => observe(policy, args),
        ("releases", _) => release(policy, args),
        ("generated", [mode, source, base, input, bundle]) if mode == "commit" => {
            generate(policy, source, base, input, bundle)
        }
        ("generated", [mode, source, head, input]) if mode == "verify" => {
            verify_generated(policy, source, head, input)
        }
        _ => Err("Unknown tracker operation or invalid arguments".into()),
    }
}
