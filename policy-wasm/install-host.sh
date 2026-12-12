#!/usr/bin/env bash
set -euo pipefail
[[ $# == 1 || $# == 2 ]] || { echo 'usage: install-host.sh DESTINATION [REVIEWED_BUNDLE_DIR]' >&2; exit 2; }
[[ $(uname -s) == Linux && $(uname -m) == x86_64 ]] || { echo 'CI host requires Linux x86_64' >&2; exit 2; }
here=$(cd -- "${2:-$(dirname -- "$0")}" && pwd -P)
expected=$(jq -er 'select(.format==1) | .host_sha256 | select(test("^[0-9a-f]{64}$"))' "$here/host.json")
raw=$(mktemp "$(dirname -- "$1")/ci-host.XXXXXXXX")
trap 'rm -f -- "$raw"' EXIT
gzip -dc -- "$here/host-linux-x86_64.gz" > "$raw"
[[ $(sha256sum "$raw" | cut -d ' ' -f 1) == "$expected" ]] || { echo 'CI host digest mismatch' >&2; exit 2; }
chmod 0755 "$raw"
mv -f -- "$raw" "$1"
