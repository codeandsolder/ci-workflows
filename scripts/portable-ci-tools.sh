#!/usr/bin/env bash
# Resolve cross-platform release tool versions from the single Linux recipe.
set -euo pipefail
[[ $# -gt 0 ]]
here=$(cd -- "$(dirname -- "$0")/.." && pwd -P)
specs=()
for tool in "$@"; do
    case "$tool" in
        cargo-nextest|cargo-hack) ;;
        *) printf 'No cross-platform tool recipe for %s\n' "$tool" >&2; exit 2 ;;
    esac
    read -r _ tag _ < <(bash "$here/languages/tools/build.sh" --info "$tool")
    version=${tag#cargo-nextest-}
    version=${version#v}
    [[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
    specs+=("$tool@$version")
done
(IFS=,; printf '%s\n' "${specs[*]}")
