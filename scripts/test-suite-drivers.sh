#!/usr/bin/env bash
# Execute the actual packaged native host + WASI planner against real Cargo
# workspace discovery and an observable strict-policy subprocess.
set -euo pipefail
provider=$(cd -- "$(dirname -- "$0")/.." && pwd -P)
scratch=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/ci-suite-fixture.XXXXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
repo="$scratch/repo"
gate="$scratch/gate"
mkdir -p "$repo/member/src" "$repo/independent/src" "$gate/scripts" "$scratch/run"
printf '[workspace]\nmembers=["member"]\nresolver="3"\n' > "$repo/Cargo.toml"
printf '[package]\nname="member"\nversion="0.1.0"\nedition="2024"\n' > "$repo/member/Cargo.toml"
printf '[package]\nname="independent"\nversion="0.1.0"\nedition="2024"\n[workspace]\n' > "$repo/independent/Cargo.toml"
touch "$repo/member/src/lib.rs" "$repo/independent/src/lib.rs"
ln -s member "$repo/alias"
ln -s "$scratch" "$repo/escape"
export RUNNER_TEMP="$scratch/run" GITHUB_OUTPUT="$scratch/output"
export STRICT_TOOLCHAIN="${RUSTUP_TOOLCHAIN:-nightly-2026-12-03}"
export TEST_LOG="$scratch/log"
cat > "$gate/scripts/strict_clippy.sh" <<'MOCK'
#!/usr/bin/env bash
set -euo pipefail
[[ $1 == --toolchain && $2 == "$STRICT_TOOLCHAIN" && $3 == --phase ]]
phase=$4
if [[ $phase != format ]]; then
    [[ $5 == --plan ]]
    if [[ $phase == preflight ]]; then
        printf '%s\n' "$RUST_SKILLS2_CARGO_ARGS" > "$6"
    else
        [[ $(cat "$6") == "$RUST_SKILLS2_CARGO_ARGS" ]]
    fi
fi
printf '%s|%s|%s|%s\n' "$phase" "$RUST_SKILLS2_WORKING_DIRECTORY" "$RUST_SKILLS2_CARGO_ARGS" "$RUST_SKILLS2_ALLOW_TEST_PANICS" >> "$TEST_LOG"
[[ ${FAIL_PHASE:-} != "$phase" || $RUST_SKILLS2_WORKING_DIRECTORY != member ]]
MOCK
cd "$repo"
run() { bash "$provider/policy-wasm/host.sh" strict-suites "$1" "$gate" "$2"; }
reject() {
    if "$@"; then printf 'Unexpected success: %s\n' "$*" >&2; exit 1; fi
}
spec='[{"name":"a","directory":"member"},{"name":"b","directory":"alias","cargo":["--locked","--lib"],"profile":"ci","allow-test-panics":true},{"name":"independent","directory":"independent","dependency-quality":false}]'
run prepare "$spec"
[[ ! -e $TEST_LOG ]]
reject run prepare '[{"name":"escape","directory":"escape"}]'
run dependency-directories "$spec"
[[ $(cat "$GITHUB_OUTPUT") == 'directories=["."]' ]]
[[ ! -e $TEST_LOG ]]
run preflight "$spec"
plan=$(sed -n 's/^plan-dir=//p' "$GITHUB_OUTPUT")
[[ -d $plan ]]
expected=$'format|.|--locked --workspace --all-targets|false\nformat|independent|--locked --workspace --all-targets|false\npreflight|member|--locked --workspace --all-targets|false\npreflight|member|--locked --lib --profile ci|true\npreflight|independent|--locked --workspace --all-targets|false'
[[ $(cat "$TEST_LOG") == "$expected" ]]
: > "$TEST_LOG"
STRICT_PLAN_DIR="$plan" FAIL_PHASE=compile reject run compile "$spec"
[[ ! -e $plan ]]
[[ $(cat "$TEST_LOG") == $'compile|member|--locked --workspace --all-targets|false\ncompile|member|--locked --lib --profile ci|true\ncompile|independent|--locked --workspace --all-targets|false' ]]
: > "$TEST_LOG"
FAIL_PHASE=preflight reject run preflight "$spec"
[[ $(cat "$TEST_LOG") == $'format|.|--locked --workspace --all-targets|false\nformat|independent|--locked --workspace --all-targets|false\npreflight|member|--locked --workspace --all-targets|false' ]]
[[ -z $(find "$RUNNER_TEMP" -maxdepth 1 -name 'strict-plan.*' -print) ]]
# Plain plan must reject unlocked resolution before any native execution.
printf '%s\n' '[{"name":"bad","cargo":["--lib"]}]' |
    reject bash "$provider/policy-wasm/run.sh" "$provider/policy-wasm/module.json" plain-suite-plan "$repo"
echo 'Strict scope canonicalization, dependency selection, phase order, failure handling and plan cleanup: PASS'
