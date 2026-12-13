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
# Keep tool storage separate from the caller source. Tracked file selection
# also prevents provider files and generated build output from becoming inputs.
if [[ $toml == true ]]; then
    taplo=$(bash "$here/languages/tools/install.sh" taplo "$tools")
    mapfile -d '' -t files < <(git ls-files -z -- '*.toml')
    if ((${#files[@]})); then
        "$taplo" fmt --check --diff -- "${files[@]}" || status=1
    fi
fi
if [[ $spelling == true ]]; then
    typos=$(bash "$here/languages/tools/install.sh" typos "$tools")
    # typos honors the repository config and ignore rules; the provider
    # checkout is excluded even when hidden files are enabled.
    "$typos" --exclude .ci-workflows --exclude .rust-skills2-gate . || status=1
fi
if [[ -n $command ]]; then
    rg=$(bash "$here/languages/tools/install.sh" rg "$tools")
    PATH="${rg%/*}:$PATH" bash -euo pipefail -c "$command" || status=1
fi
exit "$status"
