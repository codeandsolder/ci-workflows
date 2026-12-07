#!/usr/bin/env bash
set -euo pipefail
[[ $# == 3 && $1 =~ ^(pack|verify)$ && $3 =~ ^nightly-[0-9]{4}-[0-9]{2}-[0-9]{2}$ ]] || {
    echo 'usage: package-native.sh pack|verify NATIVE_BINARY nightly-YYYY-MM-DD' >&2
    exit 2
}
root=$(cd -- "$(dirname -- "$0")" && pwd -P)
binary=$(realpath -- "$2")
compiler=$3
# The Git-tracked source and build recipe, not temporary target artifacts.
source_hash=$(
    cd "$root"
    { printf '%s\0' Cargo.toml Cargo.lock build-native.sh; find src -type f -print0; } |
        LC_ALL=C sort -z | xargs -0 sha256sum | sha256sum | cut -d' ' -f1
)
binary_hash=$(sha256sum "$binary" | cut -d' ' -f1)
# Validate the actual executable format and runnable policy interface.
"$binary" concurrency "$(dirname "$root")"
if [[ $1 == pack ]]; then
    gzip -n -9 -c "$binary" >"$root/ci-policy-linux-x86_64.gz"
    printf 'compiler=%s\nsource_sha256=%s\nbinary_sha256=%s\n' "$compiler" "$source_hash" "$binary_hash" >"$root/native.sha256"
else
    expected_source=$(sed -n 's/^source_sha256=//p' "$root/native.sha256")
    expected_binary=$(sed -n 's/^binary_sha256=//p' "$root/native.sha256")
    bundled_compiler=$(sed -n 's/^compiler=//p' "$root/native.sha256")
    [[ $source_hash == "$expected_source" ]] || { echo 'Native policy source digest is stale' >&2; exit 1; }
    actual=$(gzip -dc "$root/ci-policy-linux-x86_64.gz" | sha256sum | cut -d' ' -f1)
    [[ $actual == "$expected_binary" ]] || { echo 'Native policy binary digest mismatch' >&2; exit 1; }
    identical=false
    if [[ $binary_hash == "$expected_binary" ]]; then
        identical=true
    elif [[ $compiler == "$bundled_compiler" ]]; then
        echo 'Native bundle differs from build with identical compiler and source' >&2
        exit 1
    fi
    if [[ -n ${GITHUB_OUTPUT:-} ]]; then printf 'identical=%s\n' "$identical" >>"$GITHUB_OUTPUT"; fi
    echo "Native policy bundle verified; identical=$identical"
fi
