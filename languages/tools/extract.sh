#!/usr/bin/env bash
# Verify one immutable archive and extract a complete selected executable set.
# Validate member multiplicity/type before extracting anything into the destination.
set -euo pipefail
[[ $# -ge 5 ]] || { echo 'usage: extract.sh ARCHIVE SHA256 RECIPE DIRECTORY TOOL...' >&2; exit 2; }
archive=$1
digest=$2
identity=$3
directory=$4
shift 4
[[ $digest =~ ^[0-9a-f]{64}$ && $identity =~ ^[0-9a-f]{64}$ ]]
declare -A wanted=([recipe-id]=0)
executables=()
for tool in "$@"; do
    [[ $tool =~ ^[a-z][a-z0-9-]*$ && ! ${wanted[bin/$tool]+present} ]]
    executables+=("$tool")
    wanted[bin/$tool]=0
    if [[ $tool == cross ]]; then
        executables+=(cross-util)
        wanted[bin/cross-util]=0
    fi
done
printf '%s  %s\n' "$digest" "$archive" | sha256sum --strict --check --status ||
    { echo 'CI bundle checksum mismatch' >&2; exit 2; }
mkdir -p "$directory"
stage=$(mktemp -d "$directory/.install.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
# Decompress once even for a complete tool set. The temporary uncompressed
# archive is private to the operation and removed after installation.
gzip -dc -- "$archive" > "$stage/bundle.tar"
members=("${!wanted[@]}")
LC_ALL=C tar -tvf "$stage/bundle.tar" -- "${members[@]}" > "$stage/members"
while IFS= read -r entry; do
    [[ $entry == -* ]] || { echo "Non-regular CI bundle member: $entry" >&2; exit 2; }
    member=${entry##* }
    [[ ${wanted[$member]+present} && ${wanted[$member]} == 0 ]] ||
        { echo "Unexpected or duplicate CI bundle member: $member" >&2; exit 2; }
    wanted[$member]=1
done < "$stage/members"
for member in "${members[@]}"; do
    [[ ${wanted[$member]} == 1 ]] || { echo "Missing CI bundle member: $member" >&2; exit 2; }
done
mkdir "$stage/payload"
tar -xf "$stage/bundle.tar" --no-same-owner --no-same-permissions -C "$stage/payload" -- "${members[@]}"
[[ $(<"$stage/payload/recipe-id") == "$identity" ]] ||
    { echo 'CI bundle recipe mismatch' >&2; exit 2; }
for executable in "${executables[@]}"; do
    [[ -f "$stage/payload/bin/$executable" && ! -L "$stage/payload/bin/$executable" && -s "$stage/payload/bin/$executable" ]]
done
for executable in "${executables[@]}"; do
    install -m 755 "$stage/payload/bin/$executable" "$directory/$executable"
done
