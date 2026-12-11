#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "$0")/../.."
workflow=.github/workflows/rust-sccache.yml
setup=.github/actions/setup-sccache/action.yml
finalize=.github/actions/finalize-sccache/action.yml
canary=.github/workflows/hosted-sccache-canary.yml
canary_job=.github/workflows/hosted-sccache-canary-job.yml
require() {
    local file=$1 pattern=$2
    [[ $(<"$file") == *"$pattern"* ]] || { printf 'Missing %s in %s\n' "$pattern" "$file" >&2; return 1; }
}
forbid() {
    local file=$1 pattern=$2
    [[ $(<"$file") != *"$pattern"* ]] || { printf 'Forbidden %s in %s\n' "$pattern" "$file" >&2; return 1; }
}
selector=$(sed -n 's/^[[:space:]]*\(runs-on:.*\)$/\1/p' "$workflow" | head -n 1)
expected=$(cat <<'EXPECTED'
runs-on: ${{ github.event.repository.private && fromJSON('["self-hosted","Linux","X64","local-ci"]') || inputs.runner }}
EXPECTED
)
[[ "$selector" == "$expected" ]]
for token in 'id-token:' hosted-fleet-canary SCCACHE_HOSTED_CANARY_IDENTITY; do forbid "$workflow" "$token"; done
require "$canary" 'uses: ./.github/workflows/hosted-sccache-canary-job.yml'
require "$canary_job" 'id-token: write'
require "$canary_job" "github.repository == 'codeandsolder/ci-workflows'"
require "$canary_job" "github.ref == 'refs/heads/main'"
require "$canary_job" "github.event_name == 'workflow_dispatch'"
require "$workflow" 'default: "ubuntu-24.04"'
require "$setup" 'if [[ "${{ github.event.repository.private }}" == "true" ]]'
for token in 'mode=private-local-garage' 'mode=public-actions' '[[ -x /usr/local/libexec/sccache-client ]]' '[[ -S /run/host-sccache/sccache.sock && -x /usr/local/bin/sccache ]]' 'SCCACHE_START_SERVER=0 SCCACHE_NO_AUTO_START_SERVER=1'; do
    require "$setup" "$token"
done
for token in 'RUNNER_NAME,,' SCCACHE_SERVER_PORT=4228 private-asus-garage; do forbid "$setup" "$token"; done
require "$finalize" private-local-garage
forbid "$finalize" private-asus-garage
echo 'Visibility policy: public -> hosted Ubuntu; private -> trusted locally managed Linux X64 local-ci runner, managed Garage only'
