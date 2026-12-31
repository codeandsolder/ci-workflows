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
spec='[{"name":"a","directory":"member"},{"name":"b","directory":"alias","cargo":["--locked","--lib"],"allow-test-panics":true},{"name":"independent","directory":"independent","dependency-quality":false}]'
run prepare "$spec"
[[ ! -e $TEST_LOG ]]
reject run prepare '[{"name":"escape","directory":"escape"}]'
run dependency-directories "$spec"
[[ $(cat "$GITHUB_OUTPUT") == 'directories=["."]' ]]
[[ ! -e $TEST_LOG ]]
run preflight "$spec"
plan=$(sed -n 's/^plan-dir=//p' "$GITHUB_OUTPUT")
[[ -d $plan ]]
expected=$'format|.|--locked --workspace --all-targets|false\nformat|independent|--locked --workspace --all-targets|false\npreflight|member|--locked --workspace --all-targets|false\npreflight|member|--locked --lib|true\npreflight|independent|--locked --workspace --all-targets|false'
[[ $(cat "$TEST_LOG") == "$expected" ]]
: > "$TEST_LOG"
STRICT_PLAN_DIR="$plan" FAIL_PHASE=compile reject run compile "$spec"
[[ ! -e $plan ]]
[[ $(cat "$TEST_LOG") == $'compile|member|--locked --workspace --all-targets|false\ncompile|member|--locked --lib|true\ncompile|independent|--locked --workspace --all-targets|false' ]]
: > "$TEST_LOG"
FAIL_PHASE=preflight reject run preflight "$spec"
[[ $(cat "$TEST_LOG") == $'format|.|--locked --workspace --all-targets|false\nformat|independent|--locked --workspace --all-targets|false\npreflight|member|--locked --workspace --all-targets|false' ]]
[[ -z $(find "$RUNNER_TEMP" -maxdepth 1 -name 'strict-plan.*' -print) ]]
# Plain plan must reject unlocked resolution before any native execution.
printf '%s\n' '[{"name":"bad","cargo":["--lib"]}]' |
    reject bash "$provider/policy-wasm/run.sh" "$provider/policy-wasm/module.json" plain-suite-plan "$repo"
echo 'Strict scope canonicalization, dependency selection, phase order, failure handling and plan cleanup: PASS'

# Plain-suite metadata lifetime: a managed frontend may claim a truly empty
# target but must not claim caller files. Mock only the Cargo command boundary.
mkdir "$scratch/plain-bin" "$scratch/plain-target"
cat > "$scratch/plain-bin/cargo" <<'MOCK'
#!/usr/bin/env bash
set -euo pipefail
case "$1:$2" in
nextest:list)
    metadata=$(readlink "/proc/$$/fd/1")
    printf '%s\n' "$metadata" > "$TEST_METADATA"
    [[ $metadata != "$CARGO_TARGET_DIR/"* && $(stat -c '%a' "$metadata") == 600 ]]
    [[ -z $(find "$CARGO_TARGET_DIR" -mindepth 1 -maxdepth 1 -print -quit) ]]
    printf 'list\n' >> "$TEST_LOG"
    printf '{"metadata":"test"}\n'
    [[ $FAIL_STAGE != list ]]
    ;;
nextest:run)
    [[ $3 == --binaries-metadata && $4 == "$(cat "$TEST_METADATA")" ]]
    [[ $(cat "$4") == '{"metadata":"test"}' && $(stat -c '%a' "$4") == 600 ]]
    case " $* " in
        *' --run-ignored default '*) phase=ordinary ;;
        *' --run-ignored only '*) phase=ignored ;;
        *) exit 2 ;;
    esac
    printf '%s\n' "$phase" >> "$TEST_LOG"
    [[ $FAIL_STAGE != "$phase" ]]
    ;;
test:--doc)
    [[ -s $(cat "$TEST_METADATA") ]]
    printf 'doctests\n' >> "$TEST_LOG"
    [[ $FAIL_STAGE != doctests ]]
    ;;
*) exit 2 ;;
esac
MOCK
chmod 700 "$scratch/plain-bin/cargo"
run_plain_metadata() {
    local failure=$1 expected=$2 rc=0
    : > "$TEST_LOG"
    rm -f -- "$scratch/plain-metadata"
    PATH="$scratch/plain-bin:$PATH" CARGO_TARGET_DIR="$scratch/plain-target" \
        CARGO_BUILD_BUILD_DIR="$scratch/plain-target" RUSTC_WRAPPER=sccache \
        TEST_METADATA="$scratch/plain-metadata" FAIL_STAGE="$failure" \
        bash "$provider/scripts/run-plain-test-suite.sh" 'test(=ignored)' \
            2 --locked --workspace --locked --workspace || rc=$?
    [[ $(cat "$TEST_LOG") == "$expected" ]]
    [[ -s "$scratch/plain-metadata" && ! -e $(cat "$scratch/plain-metadata") ]]
    [[ -z $(find "$scratch/plain-target" -mindepth 1 -maxdepth 1 -print -quit) ]]
    if [[ -z $failure ]]; then [[ $rc == 0 ]]; else [[ $rc != 0 ]]; fi
}
run_plain_metadata '' $'list\nordinary\nignored\ndoctests'
run_plain_metadata list 'list'
run_plain_metadata ordinary $'list\nordinary\nignored\ndoctests'
run_plain_metadata doctests $'list\nordinary\nignored\ndoctests'
echo 'Plain-suite isolated metadata, mode, graph reuse and cleanup on success/failure: PASS'
