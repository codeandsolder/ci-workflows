#!/usr/bin/env bash
set -euo pipefail
here=$(cd -- "$(dirname -- "$0")" && pwd -P)
scratch=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/ci-host.XXXXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
bash "$here/install-host.sh" "$scratch/ci-host"
"$scratch/ci-host" "$here/run.sh" "$here/module.json" "$@"
