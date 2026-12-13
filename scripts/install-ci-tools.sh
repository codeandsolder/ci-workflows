#!/usr/bin/env bash
# Install an explicit set of tools from the shared digest-verified bundle.
set -euo pipefail
[[ $# -ge 2 ]] || { echo 'usage: install-ci-tools.sh DIRECTORY TOOL [TOOL...]' >&2; exit 2; }
destination=$1
shift
here=$(cd -- "$(dirname -- "$0")/.." && pwd -P)
exec bash "$here/languages/tools/install-set.sh" "$destination" --auto "$@"
