#!/usr/bin/env bash
# The fleet controller dispatches a read-only build, then publishes only the
# verified generated blobs against the same live PR head. No candidate code
# is executed here. Default is dry-run.
set -euo pipefail
shopt -s inherit_errexit
repo=codeandsolder/ci-workflows
workflow=prepare-policy-bundles.yml
root=$(cd -- "$(dirname -- "$0")/.." && pwd -P)
candidate() (
    cd "$root"
    bash policy-wasm/bundle-candidate.sh "$scratch/repo" "$@"
)
apply=false max=2 only='' credential_helper=''
for arg in "$@"; do
    case "$arg" in
        --apply) apply=true ;;
        --max=*) max=${arg#*=} ;;
        --pr=*) only=${arg#*=} ;;
        --credential-helper=*) credential_helper=${arg#*=} ;;
        *) echo "Unknown option: $arg" >&2; exit 2 ;;
    esac
done
[[ $max =~ ^[1-9][0-9]?$ && ( -z $only || $only =~ ^[1-9][0-9]*$ ) ]] || exit 2
api() { gh api "repos/$repo/$1" "${@:2}"; }
live_pr() {
    api "pulls/$1" | jq -ce --arg repo "$repo" '
      select(.state=="open" and (.draft|not) and .user.login=="renovate[bot]"
        and .head.repo.full_name==$repo and (.head.ref|startswith("renovate/"))
        and .base.repo.full_name==$repo and .base.ref=="main")
    '
}
base=$(api git/ref/heads/main | jq -er .object.sha)
[[ $base =~ ^[0-9a-f]{40}$ ]] || exit 2
# The active timer refreshes the reviewed checkout before invoking this.
if [[ $apply == true && $(git -C "$root" rev-parse HEAD) != "$base" ]]; then
    echo 'Controller checkout is not the current reviewed main; no mutations' >&2
    exit 1
fi
scratch=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/renovate-bundles.XXXXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
git init --quiet --bare "$scratch/repo"
cd "$scratch/repo"
git remote add origin "https://github.com/$repo.git"
git config remote.origin.promisor true
git config remote.origin.partialclonefilter blob:none
if [[ -n $credential_helper ]]; then
    [[ $credential_helper == /* && -x $credential_helper ]] || { echo 'Expected executable credential helper path' >&2; exit 2; }
    git config credential.helper "$credential_helper"
fi

if [[ -n $only ]]; then
    numbers=$only
else
    numbers=$(api 'pulls?state=open&per_page=100' --paginate --slurp |
        jq -r '.[][] | select(.user.login=="renovate[bot]") | .number')
fi
actions=0 failures=0
for number in $numbers; do
    (( actions < max )) || break
    [[ $number =~ ^[1-9][0-9]*$ ]] || exit 2
    if ! pr=$(live_pr "$number"); then continue; fi
    head=$(jq -er .head.sha <<< "$pr")
    branch=$(jq -er .head.ref <<< "$pr")
    [[ $head =~ ^[0-9a-f]{40}$ ]] && git check-ref-format "refs/heads/$branch" || exit 2
    # Avoid fetching unrelated Renovate branches or running arbitrary code.
    files=$(api "pulls/$number/files?per_page=100" --paginate --slurp)
    if ! jq -e '
      [.[][] | .filename] as $paths |
      any($paths[]; .=="policy-wasm/Cargo.toml" or .=="policy-wasm/Cargo.lock" or .=="rust-toolchain.toml")
      and all($paths[]; .=="policy-wasm/Cargo.toml" or .=="policy-wasm/Cargo.lock"
        or .=="rust-toolchain.toml" or .=="policy-wasm/module.json" or .=="policy-wasm/module.wasm.gz"
        or .=="policy-wasm/host.json" or .=="policy-wasm/host-linux-x86_64.gz"
        or test("(^|/)Cargo\\.(toml|lock)$"))
      and all(.[][]; .status=="modified")
    ' <<< "$files" >/dev/null; then continue; fi
    git fetch --quiet --filter=blob:none --no-tags --no-recurse-submodules origin "$base" "$head"
    if ! state=$(candidate status "$base" "$head"); then
        printf '#%s: cannot prepare exact merged dependency inputs\n' "$number" >&2
        failures=$((failures+1))
        continue
    fi
    if [[ $state == current ]]; then
        printf '#%s %s: bundles already current\n' "$number" "$head"
        continue
    fi
    title="policy-bundles $number $head $base"
    # The workflow is read-only and always dispatched at reviewed main.
    runs=$(api "actions/workflows/$workflow/runs?branch=main&event=workflow_dispatch&head_sha=$base&per_page=100" --paginate --slurp)
    run=$(jq -c --arg title "$title" --arg base "$base" --arg repo "$repo" '
      [.[] | .workflow_runs[] | select(.display_title==$title and .event=="workflow_dispatch"
        and .head_branch=="main" and .head_sha==$base and .head_repository.full_name==$repo)]
      | sort_by(.id) | last // null
    ' <<< "$runs")
    revalidate() {
        local now
        now=$(live_pr "$number") || return 1
        [[ $(jq -er .head.sha <<< "$now") == "$head" &&
           $(jq -er .head.ref <<< "$now") == "$branch" &&
           $(api git/ref/heads/main | jq -er .object.sha) == "$base" ]]
    }
    dispatch() {
        if ! revalidate; then echo "#$number: candidate changed"; return; fi
        printf '#%s %s: %s read-only bundle build\n' "$number" "$head" "$([[ $apply == true ]] && echo dispatch || echo would-dispatch)"
        if [[ $apply == true ]]; then
            gh workflow run "$workflow" --repo "$repo" --ref main -f "pr=$number" -f "head=$head" -f "base=$base"
        fi
        actions=$((actions+1))
    }
    if [[ $run == null ]]; then dispatch; continue; fi
    if [[ $(jq -er .status <<< "$run") != completed ]]; then
        echo "#$number: exact candidate build is active"
        continue
    fi
    if [[ $(jq -er .conclusion <<< "$run") != success ]]; then
        echo "#$number: exact candidate build failed; inspect run $(jq -er .id <<< "$run")" >&2
        failures=$((failures+1))
        continue
    fi
    run_id=$(jq -er .id <<< "$run")
    [[ $run_id =~ ^[1-9][0-9]*$ ]] || exit 2
    name="policy-bundles-$head-$base"
    artifacts=$(api "actions/runs/$run_id/artifacts?per_page=100" --paginate --slurp)
    artifact=$(jq -ce --arg name "$name" '
      [.[] | .artifacts[] | select(.name==$name and .expired==false)] |
      if length<=1 then .[0] // null else error("duplicate exact candidate artifacts") end
    ' <<< "$artifacts")
    if [[ $artifact == null ]]; then
        # A successful run without an artifact is an age-held candidate.
        # Retry its inexpensive eligibility check on the next hourly sweep.
        updated=$(jq -er .updated_at <<< "$run")
        if (( $(date -u +%s) - $(date -u -d "$updated" +%s) >= 3600 )); then dispatch; fi
        continue
    fi
    id=$(jq -er .id <<< "$artifact")
    [[ $id =~ ^[1-9][0-9]*$ ]] || exit 2
    dir="$scratch/artifacts-$number"
    mkdir "$dir"
    api "actions/artifacts/$id/zip" > "$dir.zip"
    # Do not extract arbitrary archive paths or follow candidate symlinks.
    expected=$(printf '%s\n' host-linux-x86_64.gz host.json module.json module.wasm.gz | LC_ALL=C sort)
    actual=$(unzip -Z1 "$dir.zip" | LC_ALL=C sort)
    [[ $actual == "$expected" ]] || { echo "#$number: unexpected artifact contents" >&2; failures=$((failures+1)); continue; }
    for file in host-linux-x86_64.gz host.json module.json module.wasm.gz; do
        unzip -p "$dir.zip" "$file" > "$dir/$file"
    done
    if ! commit=$(candidate commit "$base" "$head" "$dir"); then
        echo "#$number: artifact verification failed" >&2
        failures=$((failures+1))
        continue
    fi
    if [[ $commit == "$head" ]]; then echo "#$number: no generated changes"; continue; fi
    git merge-base --is-ancestor "$head" "$commit"
    git merge-base --is-ancestor "$base" "$commit"
    if ! revalidate; then echo "#$number: candidate changed before publication"; continue; fi
    printf '#%s %s -> %s: %s verified bundles\n' "$number" "$head" "$commit" "$([[ $apply == true ]] && echo publish || echo would-publish)"
    if [[ $apply == true ]]; then
        # Use the existing GitHub App Git credential: unlike GITHUB_TOKEN,
        # its push triggers the complete normal PR validation workflow.
        git push --force-with-lease="refs/heads/$branch:$head" origin "$commit:refs/heads/$branch"
    fi
    actions=$((actions+1))
done
printf 'Bundle preparation: actions=%s failures=%s apply=%s\n' "$actions" "$failures" "$apply"
(( failures == 0 ))
