#!/usr/bin/env bash
# Prepare both checked-in bundles from one exact, clean candidate commit.
# Publish the four generated files together only after both targets verify.
set -euo pipefail
[[ $# == 1 && $1 == /* && -d $1 ]] || { echo 'usage: regenerate-bundles.sh ABSOLUTE_SCRATCH_PARENT' >&2; exit 2; }
root=$(git -C "$(dirname -- "$0")" rev-parse --show-toplevel)
cd "$root"
[[ -z $(git status --porcelain) ]] || { echo 'Candidate worktree must be clean' >&2; exit 1; }
revision=$(git rev-parse HEAD)
scratch=$(mktemp -d "$1/ci-policy-regenerate.XXXXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
mkdir "$scratch/source"
git archive "$revision" policy-wasm rust-toolchain.toml | tar -xf - -C "$scratch/source"
cd "$scratch/source"
compiler=$(sed -n 's/^channel = "\(nightly-[0-9-]*\)"$/\1/p' rust-toolchain.toml)
[[ $compiler =~ ^nightly-[0-9]{4}-[0-9]{2}-[0-9]{2}$ ]]
active=$(rustup show active-toolchain)
[[ $active == "$compiler "* || $active == "$compiler-"* ]] || { echo "Expected pinned compiler $compiler, got $active" >&2; exit 1; }
bash policy-wasm/build.sh "$scratch/guest"
bash policy-wasm/build-host.sh "$scratch/native"
wasm="$scratch/guest/wasm32-wasip1/release/ci-policy.wasm"
host="$scratch/native/x86_64-unknown-linux-musl/release/ci-host"
bash policy-wasm/package.sh pack "$wasm" "$compiler"
bash policy-wasm/package-host.sh pack "$host" "$compiler"
bash policy-wasm/package.sh verify "$wasm" "$compiler"
bash policy-wasm/package-host.sh verify "$host" "$compiler"
cd "$root"
[[ $(git rev-parse HEAD) == "$revision" && -z $(git status --porcelain) ]] || { echo 'Candidate changed during regeneration; refusing to replace bundles' >&2; exit 1; }
for artifact in module.json module.wasm.gz host.json host-linux-x86_64.gz; do
    cp -- "$scratch/source/policy-wasm/$artifact" "policy-wasm/$artifact"
done
printf 'Verified both bundles for %s. Commit all generated changes together.\n' "$revision"
