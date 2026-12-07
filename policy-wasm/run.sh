#!/usr/bin/env bash
# Execute the exact digest-verified native policy shipped with this revision.
set -euo pipefail
root=$(cd -- "$(dirname -- "$0")" && pwd -P)
[[ $(uname -s) == Linux && $(uname -m) == x86_64 ]] || {
    echo 'ci-policy requires Linux x86-64' >&2
    exit 2
}
scratch=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/ci-policy.XXXXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
gzip -dc -- "$root/ci-policy-linux-x86_64.gz" >"$scratch/ci-policy"
expected=$(sed -n 's/^binary_sha256=//p' "$root/native.sha256")
[[ $expected =~ ^[0-9a-f]{64}$ ]] || { echo 'Invalid policy bundle digest' >&2; exit 2; }
printf '%s  %s\n' "$expected" "$scratch/ci-policy" | sha256sum --check --status || {
    echo 'CI policy binary digest mismatch' >&2
    exit 2
}
chmod 700 "$scratch/ci-policy"
"$scratch/ci-policy" "$@"
