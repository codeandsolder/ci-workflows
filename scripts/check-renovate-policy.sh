#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
bash scripts/promote-strict-policy.sh
if [[ $(<.github/workflows/cargo-release-quarantine.yml) == *github.repository_owner* ]]; then
    echo "Do not exempt dependencies by caller ownership" >&2
    exit 1
fi
jq -e -n \
    --slurpfile fleet renovate-fleet.json \
    --slurpfile trust renovate-ci-trust-root.json \
    --slurpfile self renovate.json \
    --slurpfile upstream renovate-upstream-fork.json \
    -f scripts/check-renovate-policy.jq
echo "Shared fleet Renovate configuration, trust-root precedence and upstream scope: PASS"
