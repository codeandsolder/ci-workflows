#!/usr/bin/env bash
# Run source-only checks using the same immutable tool recipes on hosted and
# local runners. Never descend into injected provider checkouts.
set -euo pipefail
[[ $# == 5 ]] || { echo 'usage: static-quality.sh ROOT TOOL_DIR TOML SPELLING COMMAND' >&2; exit 2; }
root=$(realpath "$1")
tools=$2
toml=$3
spelling=$4
command=$5
here=$(cd -- "$(dirname -- "$0")/.." && pwd -P)
cd "$root"
status=0
selected=()
if [[ $toml == true ]]; then selected+=(taplo); fi
if [[ $spelling == true ]]; then selected+=(typos); fi
if [[ -n $command ]]; then selected+=(rg); fi
if ((${#selected[@]})); then
    tools=$(bash "$here/languages/tools/install-set.sh" "$tools" --auto "${selected[@]}")
fi
# Keep tool storage separate from the caller source. Tracked file selection
# also prevents provider files and generated build output from becoming inputs.
if [[ $toml == true ]]; then
    mapfile -d '' -t files < <(git ls-files -z -- '*.toml')
    if ((${#files[@]})); then
        "$tools/taplo" fmt --check --diff -- "${files[@]}" || status=1
    fi
fi
if [[ $spelling == true ]]; then
    # typos honors the repository config and ignore rules; the provider
    # checkout is excluded even when hidden files are enabled.
    "$tools/typos" --exclude .ci-workflows --exclude .rust-skills2-gate . || status=1
fi
if [[ -n $command ]]; then
    printf '%s\n' "$command" | bash "$here/policy-wasm/run.sh" "$here/policy-wasm/module.json" source-command "$root"
    PATH="$tools:$PATH" bash -euo pipefail -c "$command" || status=1
fi
exit "$status"
