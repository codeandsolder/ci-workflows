#!/usr/bin/env bash
set -euo pipefail
[[ $# == 3 && ( $1 == pack || $1 == verify ) && $3 =~ ^nightly-[0-9]{4}-[0-9]{2}-[0-9]{2}$ ]] || {
    echo 'usage: package.sh pack|verify COMPILED.wasm nightly-YYYY-MM-DD' >&2; exit 2;
}
operation=$1 raw=$(realpath "$2") compiler=$3
here=$(cd -- "$(dirname -- "$0")" && pwd -P)
cd "$here"
hash() { sha256sum -- "$1" | cut -d ' ' -f1; }
# The exact source-file inventory is length-independent and sorted, with
# paths relative to this package. Refuse non-regular source tree entries.
[[ -z $(find src -path src/host -prune -o ! -type d ! -type f -print -quit) ]]
source_digest=$({ printf '%s\0' Cargo.toml Cargo.lock build.sh; find src -path src/host -prune -o -type f -print0; } | LC_ALL=C sort -z | xargs -0 sha256sum -- | sha256sum | cut -d ' ' -f1)
wasmer=$(bash wasmer.sh)
"$wasmer" validate "$raw" >&2
wasm_digest=$(hash "$raw")
if [[ $operation == pack ]]; then
    gzip -n -9 -c "$raw" > module.wasm.gz
    jq -n --arg compiler "$compiler" --arg source "$source_digest" --arg wasm "$wasm_digest" \
        '{format:2,compiler:$compiler,source_sha256:$source,wasm_sha256:$wasm}' > module.json
else
    scratch=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/ci-policy-pack.XXXXXXXX")
    trap 'rm -rf -- "$scratch"' EXIT
    expected=$(jq -er 'select(.format==2) | .wasm_sha256 | select(test("^[0-9a-f]{64}$"))' module.json)
    [[ $(jq -er .source_sha256 module.json) == "$source_digest" ]] || { echo 'Bundled policy source is stale' >&2; exit 1; }
    gzip -dc module.wasm.gz > "$scratch/bundle.wasm"
    [[ $(hash "$scratch/bundle.wasm") == "$expected" ]] || { echo 'Bundled policy digest mismatch' >&2; exit 1; }
    identical=false
    if cmp -s "$raw" "$scratch/bundle.wasm"; then identical=true; fi
    if [[ $(jq -er .compiler module.json) == "$compiler" && $identical != true ]]; then
        echo 'Bundled policy differs from same compiler and source build' >&2; exit 1
    fi
    printf 'Bundled policy source and module verified (identical=%s).\n' "$identical"
    if [[ -n ${GITHUB_OUTPUT:-} ]]; then printf 'identical=%s\n' "$identical" >> "$GITHUB_OUTPUT"; fi
fi
