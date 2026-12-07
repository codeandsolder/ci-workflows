#!/usr/bin/env bash
# Verify a release archive and extract only the selected ordinary executables.
set -euo pipefail
[[ $# == 5 ]] || { echo 'usage: extract.sh ARCHIVE SHA256 RECIPE TOOL DIRECTORY' >&2; exit 2; }
archive=$1
digest=$2
identity=$3
tool=$4
directory=$5
[[ $digest =~ ^[0-9a-f]{64}$ && $identity =~ ^[0-9a-f]{64}$ && $tool =~ ^[a-z][a-z0-9-]*$ ]]
printf '%s  %s\n' "$digest" "$archive" | sha256sum --strict --check --status ||
    { echo 'CI bundle checksum mismatch' >&2; exit 2; }
[[ $(tar -xOf "$archive" recipe-id) == "$identity" ]] ||
    { echo 'CI bundle recipe mismatch' >&2; exit 2; }
mkdir -p "$directory"
stage=$(mktemp -d "$directory/.install.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
executables=("$tool")
if [[ $tool == cross ]]; then executables+=(cross-util); fi
for executable in "${executables[@]}"; do
    # Reject duplicate entries, links and malformed contents before installing.
    mapfile -t entries < <(tar -tvf "$archive" -- "bin/$executable")
    [[ ${#entries[@]} == 1 && ${entries[0]} == -* ]]
    tar -xOf "$archive" "bin/$executable" > "$stage/$executable"
    [[ -s "$stage/$executable" ]]
done
for executable in "${executables[@]}"; do
    install -m 755 "$stage/$executable" "$directory/$executable"
done
