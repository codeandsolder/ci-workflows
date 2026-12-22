#!/usr/bin/env bash
# Run on a provisioned builder against an existing project with a managed
# runtime. Use the same relative manifest as CI, without replacing either
# the profile helper or the actual offline runtime with test doubles.
set -euo pipefail
[[ $# == 1 ]] || { echo 'Usage: test-managed.sh PROJECT' >&2; exit 64; }
action=$(cd -- "$(dirname -- "$0")" && pwd -P)
cd -- "$1"
[[ -f .sccache-runtime-packages ]] || { echo 'Project runtime manifest required' >&2; exit 65; }
exec bash "$action/prepare.sh" managed .sccache-runtime-packages ''
