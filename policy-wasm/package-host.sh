#!/usr/bin/env bash
set -euo pipefail
[[ $# == 3 && ( $1 == pack || $1 == verify ) && $3 =~ ^nightly-[0-9]{4}-[0-9]{2}-[0-9]{2}$ ]] || { echo 'usage: package-host.sh pack|verify COMPILED-HOST nightly-YYYY-MM-DD' >&2; exit 2; }
operation=$1 raw=$(realpath "$2") compiler=$3
cd -- "$(dirname -- "$0")"
# shellcheck source=policy-wasm/bundle-source-digest.sh
source ./bundle-source-digest.sh
source_digest=$(policy_source_digest native)
host_digest=$(sha256sum "$raw" | cut -d ' ' -f 1)
if [[ $operation == pack ]]; then
    gzip -n -9 -c "$raw" > host-linux-x86_64.gz
    jq -n --arg compiler "$compiler" --arg source "$source_digest" --arg host "$host_digest" '{format:1,compiler:$compiler,source_sha256:$source,host_sha256:$host}' > host.json
else
    expected_source=$(jq -er 'select(.format==1) | .source_sha256' host.json)
    expected_host=$(jq -er .host_sha256 host.json)
    actual_bundle=$(gzip -dc host-linux-x86_64.gz | sha256sum | cut -d ' ' -f 1)
    [[ $source_digest == "$expected_source" ]] || {
        printf 'Bundled native source is stale: expected %s, got %s\n' "$expected_source" "$source_digest" >&2
        exit 1
    }
    [[ $actual_bundle == "$expected_host" ]] || {
        printf 'Bundled native digest mismatch: expected %s, got %s\n' "$expected_host" "$actual_bundle" >&2
        exit 1
    }
    if [[ $(jq -er .compiler host.json) == "$compiler" ]]; then
        [[ $host_digest == "$expected_host" ]] || {
            printf 'Bundled native host differs from same compiler and source build: expected %s, got %s\n' "$expected_host" "$host_digest" >&2
            exit 1
        }
    fi
    printf 'Bundled native source and host verified.\n'
fi
