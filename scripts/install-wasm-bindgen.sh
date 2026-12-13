#!/usr/bin/env bash
# wasm-bindgen's CLI must match the consumer crate revision exactly. Its
# immutable upstream release binds the selected version to an asset digest.
set -euo pipefail
[[ $# == 2 ]] || { echo 'usage: install-wasm-bindgen.sh LOCKFILE DIRECTORY' >&2; exit 2; }
[[ $(uname -s)/$(uname -m) == Linux/x86_64 ]] || { echo 'WASM browser tests require Linux x86-64' >&2; exit 2; }
root=$(git rev-parse --show-toplevel)
lockfile=$(realpath "$1")
[[ $lockfile == "$root/"* && -f $lockfile ]]
# Cargo writes package tables with one name and version per block. Require
# one exact CLI version; multiple distinct crate versions need separate runs.
mapfile -t versions < <(awk '
    /^\[\[package\]\]$/ { name=0 }
    /^name = "wasm-bindgen"$/ { name=1 }
    name && /^version = "[0-9]+\.[0-9]+\.[0-9]+"$/ {
        split($0, parts, "\""); print parts[2]; name=0
    }
' "$lockfile" | sort -u)
[[ ${#versions[@]} == 1 ]] || { echo 'Expected exactly one wasm-bindgen version in Cargo.lock' >&2; exit 2; }
version=${versions[0]}
directory=$2
repo=wasm-bindgen/wasm-bindgen
asset="wasm-bindgen-$version-x86_64-unknown-linux-musl.tar.gz"
metadata=$(gh api "repos/$repo/releases/tags/$version")
digest=$(jq -er --arg version "$version" --arg asset "$asset" '
    select(.tag_name == $version and .immutable == true and .draft == false) |
    [.assets[] | select(.name == $asset)] |
    if length == 1 then .[0].digest else error("Missing unique release asset") end |
    select(test("^sha256:[0-9a-f]{64}$")) | ltrimstr("sha256:")
' <<< "$metadata")
mkdir -p "$directory"
scratch=$(mktemp -d "$directory/.wasm-bindgen.XXXXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
curl --fail --location --silent --show-error --retry 3 --retry-all-errors \
    --connect-timeout 15 --max-time 180 --proto '=https' --proto-redir '=https' \
    --output "$scratch/archive" "https://github.com/$repo/releases/download/$version/$asset"
printf '%s  %s\n' "$digest" "$scratch/archive" | sha256sum --strict --check --status
for tool in wasm-bindgen wasm-bindgen-test-runner; do
    mapfile -t members < <(tar -tf "$scratch/archive" | awk -F/ -v name="$tool" '$NF == name')
    [[ ${#members[@]} == 1 ]]
    tar -xOf "$scratch/archive" "${members[0]}" > "$scratch/$tool"
    [[ -s "$scratch/$tool" ]]
    install -m 755 "$scratch/$tool" "$directory/$tool"
done
[[ $("$directory/wasm-bindgen" --version) == "wasm-bindgen $version" ]]
realpath "$directory"
