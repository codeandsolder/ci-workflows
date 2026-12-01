#!/usr/bin/env bash
# Install a frozen, checksummed Linux x86-64 executable into a job-scoped directory.
set -euo pipefail
[[ $# == 2 ]] || { echo "usage: install.sh TOOL DESTINATION-DIRECTORY" >&2; exit 2; }
[[ $(uname -s) == Linux && $(uname -m) == x86_64 ]] || { echo "pinned CI tools require Linux x86-64" >&2; exit 2; }
tool=$1
directory=$2
manifest="$(dirname -- "${BASH_SOURCE[0]}")/pins.json"
pin=$(jq -er --arg tool "$tool" '.[$tool] // error("unsupported pinned CI tool: " + $tool)' "$manifest")
url=$(jq -er .url <<<"$pin")
sha=$(jq -er .sha256 <<<"$pin")
format=$(jq -er .format <<<"$pin")
[[ "$url" == https://github.com/* && "$sha" =~ ^[0-9a-f]{64}$ ]]
mkdir -p -- "$directory"
directory=$(realpath -- "$directory")
archive="$directory/${url##*/}"
tmp=$(mktemp -d "$directory/.install.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
checksum() { printf '%s  %s\n' "$sha" "$1" | sha256sum --check --status; }
if [[ ! -f "$archive" ]] || ! checksum "$archive"; then
    curl --fail --location --silent --show-error --retry 3 --retry-all-errors \
        --connect-timeout 15 --max-time 120 --retry-max-time 240 \
        --proto '=https' --proto-redir '=https' --output "$tmp/archive" "$url"
    checksum "$tmp/archive"
    mv -- "$tmp/archive" "$archive"
fi
checksum "$archive"
# Extract only the pinned executable members, in a disposable directory. This
# also avoids publishing a partial executable if extraction fails.
members=$(jq -cer '.members | to_entries | if length == 0 then error("missing executable members") else .[] end' <<<"$pin")
while IFS= read -r entry; do
    name=$(jq -er .key <<<"$entry")
    member=$(jq -er .value <<<"$entry")
    [[ "$name" =~ ^[a-zA-Z0-9][a-zA-Z0-9_.-]*$ && "$member" != /* && "/$member/" != */../* ]]
    case "$format" in
        raw) [[ -z "$member" ]]; install -m 755 -- "$archive" "$tmp/$name" ;;
        tar.gz|tar.xz)
            [[ -n "$member" ]]
            tar -xf "$archive" -C "$tmp" -- "$member"
            [[ -f "$tmp/$member" && ! -L "$tmp/$member" ]]
            if [[ "$member" != "$name" ]]; then install -m 755 -- "$tmp/$member" "$tmp/$name"; else chmod 755 -- "$tmp/$name"; fi
            ;;
        *) echo "unsupported pinned CI archive: $format" >&2; exit 2 ;;
    esac
    mv -- "$tmp/$name" "$directory/$name"
done <<<"$members"
[[ -x "$directory/$tool" ]]
printf '%s\n' "$directory/$tool"
