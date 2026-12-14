#!/usr/bin/env bash
set -uo pipefail
root=$(cd -- "$(dirname -- "$0")/.." && pwd -P)
status=0
# Probe the actual guest before inspecting the fleet. A broken runtime must
# not trigger one failed download or guest startup per open pull request.
if printf '%s\n' '{"op":"hold","log":""}' | \
    bash "$root/policy-wasm/run.sh" "$root/policy-wasm/module.json" renovate-recheck "$root" | \
    jq -e '.eligible == false and .reason == "not-a-quarantine-hold"' >/dev/null; then
    bash "$root/policy-wasm/host.sh" renovate-recheck --apply --max=10 --grace-minutes=15 || status=1
else
    echo 'Renovate quarantine guest preflight failed; skipping fleet scan' >&2
    status=1
fi
bash "$root/scripts/prepare-renovate-bundles.sh" --apply --max=2 --credential-helper=/usr/local/bin/github-app-git-credential || status=1
exit "$status"
