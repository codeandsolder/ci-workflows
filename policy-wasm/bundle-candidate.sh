#!/usr/bin/env bash
# Exact-tree preparation/verification for the Renovate bundle controller.
# The publication path never executes candidate code or a generated executable.
set -euo pipefail
shopt -s inherit_errexit
# This helper is loaded from the reviewed checkout, not the candidate snapshot.
# shellcheck source=policy-wasm/bundle-source-digest.sh
source policy-wasm/bundle-source-digest.sh
# Run from the reviewed checkout. Git operations may target an isolated bare
# repository instead of that checkout, without sourcing anything from it.
[[ $# -ge 4 ]] || exit 2
repository=$(realpath "$1")
shift
git() { command git -C "$repository" "$@"; }
inputs=(policy-wasm/Cargo.toml policy-wasm/Cargo.lock rust-toolchain.toml)
outputs=(policy-wasm/module.json policy-wasm/module.wasm.gz policy-wasm/host.json policy-wasm/host-linux-x86_64.gz)
die() { printf '%s\n' "$*" >&2; exit 2; }
sha() { [[ $1 =~ ^[0-9a-f]{40}$ ]] && [[ $(git cat-file -t "$1") == commit ]]; }
tree_for() {
    local base=$1 head=$2 ancestor path permitted changed=0 tree input output stripped virtual blob
    if ! sha "$base" || ! sha "$head"; then die 'Expected exact commit IDs'; fi
    ancestor=$(git merge-base "$base" "$head")
    # Inspect the branch delta, not the base's unrelated updates.
    git diff --name-only -z --no-renames "$ancestor" "$head" > "$scratch/changed"
    while IFS= read -r -d '' path; do
        permitted=false
        for input in "${inputs[@]}"; do
            if [[ $path == "$input" ]]; then permitted=true; changed=1; fi
        done
        for output in "${outputs[@]}"; do
            if [[ $path == "$output" ]]; then permitted=true; fi
        done
        # A grouped Cargo update may change other tracked workspaces too.
        # Only existing Cargo manifests and locks are eligible alongside the
        # policy inputs; no script, source, workflow or new path is accepted.
        case "$path" in Cargo.toml|Cargo.lock|*/Cargo.toml|*/Cargo.lock) permitted=true ;; esac
        [[ $permitted == true ]] || die "Non-bundle candidate path: $path"
        [[ $(git ls-tree "$ancestor" -- "$path" | cut -d ' ' -f1) == 100644 ]] ||
            die "Candidate adds or changes the type of a tracked path: $path"
        [[ $(git ls-tree "$head" -- "$path" | cut -d ' ' -f1) == 100644 ]] ||
            die "Candidate path is not a regular tracked file: $path"
    done < "$scratch/changed"
    (( changed )) || die 'No bundle input changes'
    # Generated blobs are derived, not merge inputs. Ignore conflicts in
    # those files alone, while still performing a real three-way merge of
    # every dependency input and refusing conflicts in source/lockfile.
    export GIT_INDEX_FILE="$scratch/merge-index"
    git read-tree "$head"
    for output in "${outputs[@]}"; do
        blob=$(git rev-parse "$ancestor:$output")
        git update-index --cacheinfo "100644,$blob,$output"
    done
    stripped=$(git write-tree)
    virtual=$(git -c user.name='CI bundle preparation' -c user.email='ci-bundles@users.noreply.github.com' commit-tree "$stripped" -p "$ancestor" -m 'Merge dependency inputs without generated blobs')
    tree=$(git merge-tree --write-tree "$base" "$virtual") || die 'Candidate inputs conflict with current base'
    git read-tree "$tree"
    # Preserve previously prepared branch outputs for the no-op test. A
    # changed base/source digest still requires regenerating both artifacts.
    for output in "${outputs[@]}"; do
        if ! git diff --quiet "$ancestor" "$head" -- "$output"; then
            blob=$(git rev-parse "$head:$output")
            git update-index --cacheinfo "100644,$blob,$output"
        fi
    done
    tree=$(git write-tree)
    unset GIT_INDEX_FILE
    [[ $tree =~ ^[0-9a-f]{40}$ ]] || die 'Invalid merged tree'
    printf '%s\n' "$tree"
}
snapshot() {
    mkdir "$scratch/source"
    git archive "$tree" policy-wasm rust-toolchain.toml | tar -xf - -C "$scratch/source"
}
verify() (
    local artifacts=$1 compiler module_source host_source wasm native name
    cd "$scratch/source/policy-wasm"
    compiler=$(sed -n 's/^channel = "\(nightly-[0-9-]*\)"$/\1/p' ../rust-toolchain.toml)
    [[ $compiler =~ ^nightly-[0-9]{4}-[0-9]{2}-[0-9]{2}$ ]] || return 1
    for name in module.json module.wasm.gz host.json host-linux-x86_64.gz; do
        [[ -f "$artifacts/$name" && ! -L "$artifacts/$name" ]] || return 1
    done
    module_source=$(policy_source_digest guest) || return 1
    host_source=$(policy_source_digest native) || return 1
    wasm=$(gzip -dc -- "$artifacts/module.wasm.gz" | sha256sum | cut -d ' ' -f1) || return 1
    native=$(gzip -dc -- "$artifacts/host-linux-x86_64.gz" | sha256sum | cut -d ' ' -f1) || return 1
    jq -e --arg c "$compiler" --arg s "$module_source" --arg h "$wasm" \
        '. == {format:2,compiler:$c,source_sha256:$s,wasm_sha256:$h}' "$artifacts/module.json" >/dev/null || return 1
    jq -e --arg c "$compiler" --arg s "$host_source" --arg h "$native" \
        '. == {format:1,compiler:$c,source_sha256:$s,host_sha256:$h}' "$artifacts/host.json" >/dev/null
)
commit_tree() {
    local tree_id=$1 base=$2 head=$3 message=$4
    local -a parents=(-p "$head")
    if ! git merge-base --is-ancestor "$base" "$head"; then parents+=(-p "$base"); fi
    git -c user.name='CI bundle preparation' -c user.email='ci-bundles@users.noreply.github.com' \
        commit-tree "$tree_id" "${parents[@]}" -m "$message"
}
[[ $# -ge 3 ]] || die 'usage: bundle-candidate.sh REPOSITORY tree|prepare|status|commit BASE HEAD [ARTIFACT_DIR]'
operation=$1 base=$2 head=$3
scratch=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/ci-bundle-candidate.XXXXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
tree=$(tree_for "$base" "$head")
case "$operation" in
    tree) [[ $# == 3 ]] || die 'Unexpected arguments'; printf '%s\n' "$tree"; exit ;;
    prepare)
        [[ $# == 3 ]] || die 'Unexpected arguments'
        # Only the read-only build job invokes prepare.
        [[ -z $(git status --porcelain) ]] || die 'Candidate workspace must be clean'
        # Bootstrap only from the reviewed base binaries, never from a
        # previous candidate artifact. Build and quarantine use this checkout.
        export GIT_INDEX_FILE="$scratch/prepare-index"
        git read-tree "$tree"
        for output in "${outputs[@]}"; do
            blob=$(git rev-parse "$base:$output")
            git update-index --cacheinfo "100644,$blob,$output"
        done
        tree=$(git write-tree)
        unset GIT_INDEX_FILE
        prepared=$(commit_tree "$tree" "$base" "$head" 'Prepare exact merged dependency candidate')
        git checkout --detach "$prepared" >&2
        exit ;;
    status|commit) ;;
    *) die 'Unknown operation' ;;
esac
snapshot
if [[ $operation == status ]]; then
    [[ $# == 3 ]] || die 'Unexpected arguments'
    if verify "$scratch/source/policy-wasm"; then echo current; else echo stale; fi
    exit
fi
[[ $# == 4 ]] || die 'commit requires artifact directory'
artifacts=$(realpath "$4")
verify "$artifacts" || die 'Generated bundles do not match exact candidate source and compiler'
# A private temporary index preserves every non-generated object and avoids
# checking out a candidate in the publication process.
export GIT_INDEX_FILE="$scratch/index"
git read-tree "$tree"
for output in "${outputs[@]}"; do
    blob=$(git hash-object -w -- "$artifacts/${output##*/}")
    git update-index --cacheinfo "100644,$blob,$output"
done
updated=$(git write-tree)
if [[ $updated == "$tree" ]]; then
    echo "$head"
else
    commit_tree "$updated" "$base" "$head" 'Regenerate verified policy bundles'
fi
