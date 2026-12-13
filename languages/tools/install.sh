#!/usr/bin/env bash
# Resolve a single pinned tool through the shared set installer.
set -euo pipefail
[[ $# == 2 || $# == 3 && ( $3 == --candidate || $3 == --published ) ]] || { echo 'usage: install.sh TOOL DESTINATION [--candidate|--published]' >&2; exit 2; }
here=$(cd -- "$(dirname -- "$0")" && pwd -P)
directory=$(bash "$here/install-set.sh" "$2" "${3:---auto}" "$1")
printf '%s\n' "$directory/$1"
