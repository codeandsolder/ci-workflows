#!/usr/bin/env bash
set -uo pipefail
root=$(cd -- "$(dirname -- "$0")/.." && pwd -P)
status=0
bash "$root/policy-wasm/host.sh" renovate-recheck --apply --max=10 --grace-minutes=15 || status=1
bash "$root/scripts/prepare-renovate-bundles.sh" --apply --max=2 --credential-helper=/usr/local/bin/github-app-git-credential || status=1
exit "$status"
