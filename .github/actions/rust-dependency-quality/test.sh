#!/usr/bin/env bash
# Real native host and WASI guest, controlled external scanner processes.
set -euo pipefail
provider=$(cd -- "$(dirname -- "$0")/../../.." && pwd -P)
scratch=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/dependency-fixture.XXXXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
repo="$scratch/caller"
mkdir -p "$repo/a" "$repo/b" "$scratch/bin" "$scratch/run"
printf '[workspace]\n' > "$repo/a/Cargo.toml"
printf '[workspace]\n' > "$repo/b/Cargo.toml"
ln -s a "$repo/alias"
ln -s "$scratch" "$repo/escape"
bash "$provider/policy-wasm/install-host.sh" "$scratch/host"
bash "$provider/policy-wasm/wasmer.sh" >/dev/null
export RUNNER_TEMP="$scratch/run" GITHUB_WORKSPACE="$repo" GITHUB_OUTPUT="$scratch/output" GITHUB_STEP_SUMMARY="$scratch/summary"
export DEPENDENCY_DIRECTORIES='["a","b","a","alias"]' DEPENDENCY_SCANNERS_INSTALLED=success
export DEPENDENCY_ANOINT_BINARY="$scratch/bin/cargo-anoint"
export SCAN_STARTED="$scratch/started" SCAN_RELEASE="$scratch/release" SCAN_PID="$scratch/pid" SCAN_ANOINT_JSON="$scratch/anoint.json"
cat > "$scratch/bin/cargo-deny" <<'MOCK'
#!/usr/bin/env bash
set -euo pipefail
echo "$$" > "$SCAN_PID"
touch "$SCAN_STARTED"
while [[ ! -e "$SCAN_RELEASE" ]]; do sleep 0.05; done
printf '%s\n' '{"type":"log","fields":{"level":"INFO","message":"scanned"}}' >&2
MOCK
cat > "$scratch/bin/cargo-machete" <<'MOCK'
#!/usr/bin/env bash
printf '%s\n' '{"crates":[{"package_name":"fixture","manifest_path":"Cargo.toml","unused":["local_helper"]}]}'
exit 1
MOCK
cat > "$scratch/bin/cargo-anoint" <<'MOCK'
#!/usr/bin/env bash
set -euo pipefail
if [[ ${SCAN_BROKEN:-} == 1 ]]; then echo 'error: failed to download dependency in offline mode' >&2; exit 101; fi
cat "$SCAN_ANOINT_JSON"
MOCK
chmod +x "$scratch/bin/"*
export PATH="$scratch/bin:$PATH"
printf '%s\n' '{"cargo_anoint_version":"fixture","workspace_scan":true,"packages":[{"name":"fixture","version":"0.1.0","manifest_path":"Cargo.toml","dependency_suggestions":[]}]}' > "$SCAN_ANOINT_JSON"
cd "$repo"
run() { "$scratch/host" "$provider/policy-wasm/run.sh" "$provider/policy-wasm/module.json" dependency-scan "$@"; }
reject() { if "$@"; then printf 'Unexpected success: %s\n' "$*" >&2; exit 1; fi; }
state=''
cleanup() {
    if [[ -n $state && -d $state ]]; then run finish "$state" false || true; fi
    rm -rf -- "$scratch"
}
trap cleanup EXIT
wait_started() {
    for ((attempt=0;attempt<200;attempt++)); do
        if [[ -e $SCAN_STARTED ]]; then return; fi
        sleep 0.05
    done
    echo 'Scanner did not start' >&2
    exit 1
}
start() {
    : > "$GITHUB_OUTPUT"
    rm -f -- "$SCAN_STARTED" "$SCAN_RELEASE" "$GITHUB_STEP_SUMMARY"
    run start
    state=$(sed -n 's/^scan-state=//p' "$GITHUB_OUTPUT")
    wait_started
    [[ -d $state && ! -e $state/status.json ]]
}
run validate
for invalid in '[]' '["escape"]' '["../"]' '[1]' '["/"]'; do
    DEPENDENCY_DIRECTORIES="$invalid" reject run validate
done
reject run finish "$scratch" false
start
touch "$SCAN_RELEASE"
run finish "$state" true
jq -e '.status == "success"' "$state/report/run-status.json"
jq -e 'map(.directory) == ["a","b"]' "$state/report/index.json"
jq -e '.installed and .anointInstalled and .present and (.audit.failed or .unused.failed or .anoint.failed | not) and (.unused.findings | map(.dependency)) == ["local_helper"]' "$state/report/workspace-0/results.json"
jq -eRs 'contains("Rust dependency health")' "$GITHUB_STEP_SUMMARY" >/dev/null
run finish "$state" false
state=''
start
pid=$(cat "$SCAN_PID")
run finish "$state" false
[[ ! -e $state && ! -e $GITHUB_STEP_SUMMARY ]]
jq -eRs 'split("\n") | any(startswith("report-root="))' "$GITHUB_OUTPUT" >/dev/null && exit 1
if [[ -r /proc/$pid/cmdline ]]; then
    jq -eRs --arg scanner "$scratch/bin/cargo-deny" 'contains($scanner)' "/proc/$pid/cmdline" >/dev/null && exit 1
fi
state=''
jq '.packages[0].dependency_suggestions += [{"kind":"CapabilityOverlap","current":"wreq+reqwest","recommended":"wreq","reason":"overlap","impact":"Medium"}]' "$SCAN_ANOINT_JSON" > "$scratch/conflict"
mv "$scratch/conflict" "$SCAN_ANOINT_JSON"
start
touch "$SCAN_RELEASE"
reject run finish "$state" true
jq -e '.status == "failed" and (.reason | contains("Unresolved dependency provider overlaps"))' "$state/report/run-status.json"
jq -e '.anoint.failed == false and .anoint.findings[0].kind == "CapabilityOverlap"' "$state/report/workspace-1/results.json"
run finish "$state" false
state=''
# Synchronous path preserves the actual scanner diagnostic and both reports.
touch "$SCAN_RELEASE"
SCAN_BROKEN=1 reject run run
jq -e '.anoint.failed and .anointExitCode == 101 and (.anointStderr | contains("offline mode"))' "$RUNNER_TEMP/rust-dependency-quality/workspace-0/results.json"
echo 'Dependency scan: workspace identity, overlap, cancellation, report publication and mandatory failures: PASS'
