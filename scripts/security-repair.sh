#!/usr/bin/env bash
# Audit every tracked Cargo.lock and submit verified, narrowly scoped repairs.
# Use the existing GitHub App credential helper (gh and Git) and the immutable
# shared CI scanner. No compiler invocation or independently pinned scanner.
set -euo pipefail
usage() {
    echo 'Usage: security-repair.sh SCANNER SCRATCH_DIRECTORY [--apply] [--max-prs N] (--fleet|OWNER/REPOSITORY...)'
}
[[ $# -ge 3 ]] || { usage >&2; exit 2; }
scanner=$(realpath -e "$1")
scratch=$(realpath -e "$2")
shift 2
[[ -x $scanner && -d $scratch ]]
apply=false
fleet=false
maximum=5
repos=()
while (($#)); do
    case "$1" in
        --apply) apply=true ;;
        --fleet) fleet=true ;;
        --max-prs) shift; maximum=${1:?missing maximum} ;;
        codeandsolder/*) repos+=("$1") ;;
        *) usage >&2; exit 2 ;;
    esac
    shift
done
[[ $maximum =~ ^[1-9][0-9]*$ ]]
if [[ $fleet == true ]]; then
    [[ ${#repos[@]} == 0 ]]
    inventory=$(gh api --paginate installation/repositories --jq '.repositories[]|select(.archived==false and .disabled==false)|.full_name')
    mapfile -t repos < <(printf '%s\n' "$inventory" | sort -u)
fi
[[ ${#repos[@]} -gt 0 ]]
# Fail before creating any checkout if the supplied scanner cannot audit exact
# lockfiles, including generated and non-workspace locks.
[[ $("$scanner" anoint --help) == *--lockfile* ]]
run=$(mktemp -d "$scratch/security-repair.XXXXXXXX")
trap 'rm -rf -- "$run"' EXIT
# A shared advisory report is considered complete only with an explicit
# inventory size and typed findings. Errors never count as a clean audit.
report_valid() {
    jq -e '.status == "complete" and (.checked|type=="number") and (.findings|type=="array") and all(.findings[]; (.crate_name|type=="string") and (.version|type=="string") and (.advisories|type=="array") and all(.advisories[]; (.id|type=="string") and has("informational")))' "$1" >/dev/null
}
security_findings() {
    jq -r '.findings[] | .crate_name as $name | .version as $version | .advisories[] | select(.informational==null) | [$name,$version,.id] | @tsv' "$1" | sort -u
}
# Use exit statuses and structured reports, not the scanner's presentation.
scan() {
    local lock=$1 output=$2
    "$scanner" anoint --security-only --lockfile "$lock" --json > "$output" && report_valid "$output"
}
# Only enable native automerge when the target has real required CI checks.
# Without an active rule, gh --auto can immediately merge a PR.
enable_protected_automerge() {
    local repo=$1 branch=$2 url=$3 rules protection
    if rules=$(gh api "repos/$repo/rules/branches/$branch" 2>/dev/null) &&
        jq -e 'any(.[]; .type == "required_status_checks" and (.parameters.required_status_checks|length)>0)' <<< "$rules" >/dev/null; then
        gh pr merge "$url" --auto --squash
    elif protection=$(gh api "repos/$repo/branches/$branch/protection" 2>/dev/null) &&
        jq -e '((.required_status_checks.contexts // [])|length)>0 or ((.required_status_checks.checks // [])|length)>0' <<< "$protection" >/dev/null; then
        gh pr merge "$url" --auto --squash
    else
        printf '%s: native required-check protection unavailable; repair PR awaits verified CI merge\n' "$repo"
    fi
}
emitted=0
failures=0
audit_repo() (
    set -euo pipefail
    repo=$1
    [[ $repo =~ ^codeandsolder/[a-zA-Z0-9_.-]+$ ]] || exit 2
    case "$repo" in codeandsolder/anubis|codeandsolder/hayro) exit 0 ;; esac
    checkout="$run/repo"
    rm -rf -- "$checkout"
    trap 'rm -rf -- "$checkout"' EXIT
    gh api "repos/$repo" --jq 'select(.archived==false and .disabled==false)|.default_branch' > "$run/default"
    read -r default < "$run/default" || exit 0
    git clone --quiet --filter=blob:none --no-checkout --depth=1 --single-branch --branch "$default" "https://github.com/$repo.git" "$checkout"
    cd "$checkout"
    base=$(git rev-parse HEAD)
    git ls-tree -r --name-only -z HEAD > "$run/paths"
    locks=()
    vulnerable=()
    : > "$run/unresolved"
    while IFS= read -r -d '' path; do
        case "$path" in Cargo.lock|*/Cargo.lock) ;; *) continue ;; esac
        # A tracked symlink is not a lockfile; reject rather than follow it.
        [[ $(git ls-tree HEAD -- "$path" | cut -d' ' -f1) =~ ^100(644|755)$ ]] ||
            { echo "$repo: unsupported lockfile mode: $path" >&2; exit 2; }
        locks+=("$path")
        git show "HEAD:$path" > "$run/lock"
        if ! scan "$run/lock" "$run/report"; then
            echo "$repo: audit unavailable for $path" >&2; exit 2
        fi
        findings=$(security_findings "$run/report")
        if [[ -n $findings ]]; then
            vulnerable+=("$path")
            printf '%s: %s\n%s\n' "$repo" "$path" "$findings"
        fi
    done < "$run/paths"
    printf '%s: %s tracked lockfiles; %s affected\n' "$repo" "${#locks[@]}" "${#vulnerable[@]}"
    [[ ${#vulnerable[@]} -gt 0 && $apply == true && $emitted -lt $maximum ]] || exit 0
    # Do not compete with existing dedicated security repairs. Renovate can
    # submit the same fixed version via its vulnerability alert workflow.
    open=$(gh pr list -R "$repo" --state open --limit 100 --json number,title,headRefName,author)
    if jq -e 'any(.[]; (.headRefName|startswith("automation/security-repair-")) or ((.author.login // "")|test("renovate")) and ((.title|test("security|vulnerab";"i")) or (.headRefName|test("vulnerab";"i"))))' <<< "$open" >/dev/null; then
        echo "$repo: dedicated security PR already open"
        exit 0
    fi
    git checkout --quiet --detach "$base"
    for path in "${vulnerable[@]}"; do
        manifest="${path%Cargo.lock}Cargo.toml"
        # Standalone imported compiler lockfiles require source-specific
        # materialization and are reported for implementation.
        if [[ ! -f $manifest ]]; then
            printf '%s: no adjacent manifest; source-specific repair required\n' "$path" >> "$run/unresolved"
            continue
        fi
        if ! metadata=$(cargo metadata --no-deps --format-version 1 --manifest-path "$manifest"); then
            printf '%s: Cargo workspace discovery failed\n' "$path" >> "$run/unresolved"
            continue
        fi
        root=$(jq -er .workspace_root <<< "$metadata")
        if [[ $(realpath -e "$root/Cargo.lock") != "$(realpath -e "$path")" ]]; then
            printf '%s: not its workspace lockfile\n' "$path" >> "$run/unresolved"
            continue
        fi
        # Independently compare the original and repaired full locked graph.
        # Partial progress is useful, but never accept a newly introduced
        # vulnerability or an unavailable scan.
        scan "$path" "$run/report"
        security_findings "$run/report" > "$run/before"
        "$scanner" anoint --fix-security --manifest-path "$manifest" --json > "$run/fix" || true
        if ! scan "$path" "$run/report"; then
            echo "$repo: post-repair OSV audit unavailable for $path" >&2
            exit 2
        fi
        security_findings "$run/report" > "$run/after"
        if [[ -n $(comm -13 "$run/before" "$run/after") ||
              -z $(comm -23 "$run/before" "$run/after") ]] || git diff --quiet -- "$path"; then
            git restore --source=HEAD -- "$path"
            printf '%s: repair requires manifest or source changes\n' "$path" >> "$run/unresolved"
            continue
        fi
        if [[ -s "$run/after" ]]; then
            printf '%s: partial repair; remaining findings need implementation\n' "$path" >> "$run/unresolved"
        fi
        git add -- "$path"
        # No tool may silently edit other manifests, source or untracked files.
        if ! git diff --quiet || [[ -n $(git ls-files --others --exclude-standard) ]]; then
            echo "$repo: repair modified files outside the selected lockfile" >&2
            exit 2
        fi
    done
    # Preserve the detailed remaining findings for the implementing worker.
    if [[ -s "$run/unresolved" ]]; then
        title='Dependency security repair requires source changes'
        {
            printf 'Automated lockfile repair could not resolve every affected workspace at %s.\n\n' "$base"
            cat "$run/unresolved"
            printf '\nRemaining exact security findings after proposed lockfile repairs:\n'
            for path in "${vulnerable[@]}"; do
                scan "$path" "$run/report"
                findings=$(security_findings "$run/report")
                if [[ -n $findings ]]; then
                    printf '\n%s\n%s\n' "$path" "$findings"
                fi
            done
        } > "$run/issue"
        number=$(gh issue list -R "$repo" --state open --search "$title in:title" --json number,title --jq ".[]|select(.title==\"$title\")|.number" | head -1)
        if [[ -n $number ]]; then gh issue edit "$number" -R "$repo" --body-file "$run/issue" >/dev/null
        else gh issue create -R "$repo" --title "$title" --body-file "$run/issue"; fi
    fi
    if ! git diff --quiet || [[ -n $(git ls-files --others --exclude-standard) ]]; then
        echo "$repo: repair modified files outside approved lockfiles" >&2
        exit 2
    fi
    git diff --cached --quiet && exit 0
    [[ $(gh api "repos/$repo/git/ref/heads/$default" --jq .object.sha) == "$base" ]] ||
        { echo "$repo: main changed during repair; retry on fresh base"; exit 0; }
    branch="automation/security-repair-${base:0:12}"
    git switch --quiet -c "$branch"
    git commit -m 'Repair OSV-verified Cargo lockfile vulnerabilities'
    git push -u origin "HEAD:refs/heads/$branch"
    url=$(gh pr create -R "$repo" --head "$branch" --base "$default" --title 'Repair OSV-verified Cargo lockfile vulnerabilities' --body 'Automated targeted Cargo updates. Every modified lockfile was independently re-audited against OSV; only lockfiles changed. Mandatory CI and normal quarantine policy remain authoritative.')
    enable_protected_automerge "$repo" "$default" "$url"
    echo "$url"
    exit 10
)
for repo in "${repos[@]}"; do
    rc=0
    # Do not invoke the function in a conditional: that disables errexit
    # inside Bash functions. Run it in an independent shell context.
    set +e
    audit_repo "$repo"
    rc=$?
    set -e
    if [[ $rc == 10 ]]; then emitted=$((emitted+1))
    elif [[ $rc != 0 ]]; then failures=$((failures+1)); fi
done
printf 'Created %d verified repair PR(s); %d repository audit failure(s)\n' "$emitted" "$failures"
((failures == 0))
