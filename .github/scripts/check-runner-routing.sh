#!/usr/bin/env bash
set -euo pipefail
workflow=$(<.github/workflows/rust-sccache.yml)
setup=$(<.github/actions/setup-sccache/action.yml)
finalize=$(<.github/actions/finalize-sccache/action.yml)
caller=$(<.github/workflows/hosted-sccache-canary.yml)
canary=$(<.github/workflows/hosted-sccache-canary-job.yml)
selector=$(awk '/^[[:space:]]*runs-on:/ {sub(/^[[:space:]]*/, ""); print; exit}' <<< "$workflow")
# shellcheck disable=SC2016 # Literal Actions expression.
[[ $selector == 'runs-on: ${{ github.event.repository.private && fromJSON('\''["self-hosted","Linux","X64","local-ci"]'\'') || inputs.runner }}' ]]
[[ $workflow != *id-token:* && $workflow != *hosted-fleet-canary* && $workflow != *SCCACHE_HOSTED_CANARY_IDENTITY* ]]
[[ $caller == *'uses: ./.github/workflows/hosted-sccache-canary-job.yml'* ]]
for invariant in 'id-token: write' "github.repository == 'codeandsolder/ci-workflows'" "github.ref == 'refs/heads/main'" "github.event_name == 'workflow_dispatch'"; do
    [[ $canary == *"$invariant"* ]]
done
[[ $workflow =~ default:\ \"ubuntu-[0-9]+\.[0-9]+\" ]]
# shellcheck disable=SC2016 # Literal Actions expression.
for invariant in 'if [[ "${{ github.event.repository.private }}" == "true" ]]' mode=private-local-garage mode=public-actions '[[ -x /usr/local/libexec/sccache-client ]]' '[[ -S /run/host-sccache/sccache.sock && -x /usr/local/bin/sccache ]]' 'SCCACHE_START_SERVER=0 SCCACHE_NO_AUTO_START_SERVER=1'; do
    [[ $setup == *"$invariant"* ]]
done
[[ $setup != *RUNNER_NAME,,* && $setup != *SCCACHE_SERVER_PORT=4228* && $setup != *private-asus-garage* ]]
[[ $finalize == *private-local-garage* && $finalize != *private-asus-garage* ]]
printf 'Visibility policy: public hosted Ubuntu, private managed Linux x64; isolated OIDC canary: PASS\n'
