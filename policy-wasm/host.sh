#!/usr/bin/env bash
set -euo pipefail
here=$(cd -- "$(dirname -- "$0")" && pwd -P)
module="$here/module.json"
if [[ ${1:-} == --module ]]; then
    [[ $# -ge 3 ]] || exit 2
    module=$(realpath "$2")
    shift 2
fi
scratch=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/ci-host.XXXXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
bash "$here/install-host.sh" "$scratch/ci-host"
"$scratch/ci-host" "$here/run.sh" "$module" "$@"
