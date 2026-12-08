#!/usr/bin/env bash
set -euo pipefail
provider=$(cd -- "$(dirname -- "$0")/../../.." && pwd -P)
scratch=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/impact-driver.XXXXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
repo="$scratch/caller"
mkdir -p "$repo/nested workspace" "$scratch/bin" "$scratch/run" "$scratch/target"
printf '[workspace]\n' > "$repo/Cargo.toml"
printf '[workspace]\n' > "$repo/nested workspace/Cargo.toml"
git -C "$repo" init -q
git -C "$repo" add .
git -C "$repo" -c user.name=CI -c user.email=ci@example.invalid -c commit.gpgsign=false commit -qm fixture
bash "$provider/policy-wasm/install-host.sh" "$scratch/host"
export RUNNER_TEMP="$scratch/run" CARGO_TARGET_DIR="$scratch/target" GITHUB_WORKSPACE="$repo"
export GITHUB_OUTPUT="$scratch/output" GITHUB_STEP_SUMMARY="$scratch/summary"
export INVOCATIONS="$scratch/invocations" MOCK_COLLECTOR="$scratch/bin/cargo-affected"
export PATH="$scratch/bin:$PATH"
cat > "$scratch/bin/rustc" <<'MOCK'
#!/usr/bin/env bash
printf 'rustc fixture\nhost: x86_64-unknown-linux-gnu\n'
MOCK
cat > "$scratch/bin/cargo" <<'MOCK'
#!/usr/bin/env bash
set -euo pipefail
if [[ $1 == locate-project ]]; then printf '%s/Cargo.toml\n' "$PWD"; exit 0; fi
jq -cn --arg cwd "$PWD" --args '$ARGS.positional | {cwd:$cwd,args:.}' -- "$@" >> "$INVOCATIONS"
if [[ $1 == test ]]; then exit 0; fi
[[ $1 == affected ]]
mode=$2
shift 2
state= report= output=
while (( $# )); do
    case "$1" in
        --state-dir) state=$2; shift ;;
        --report-json) report=$2; shift ;;
        --output) output=$2; shift ;;
        --shard-output) output=$2; shift ;;
        --) break ;;
    esac
    shift
done
mkdir -p "$state"
printf 'coverage db\n' > "$state/coverage.db"
if [[ -n "$output" ]]; then printf 'artifact fixture\n' > "$output"; fi
if [[ -n "$report" ]]; then
    printf '%s\n' '{"cache":{"status":"hit-exact"},"selection":{"summary":{"mode":"selection"},"selected_tests":[{"binary_id":"fixture","test_name":"ok"}]}}' > "$report"
fi
printf '%s\n' '{"type":"suite","event":"started","nextest":{"crate":"fixture","test_binary":"fixture","kind":"lib"}}' '{"type":"test","event":"ok","name":"fixture::fixture$ok","exec_time":1.5}'
if [[ ${MOCK_FAIL:-} == 1 && $PWD == */nested\ workspace ]]; then
    printf '%s\n' '{"type":"test","event":"failed","name":"fixture::fixture$missed","exec_time":0.5}'
    exit 1
fi
MOCK
printf '#!/usr/bin/env bash\nexit 0\n' > "$MOCK_COLLECTOR"
chmod +x "$scratch/bin/"*
cd "$repo"
run() { "$scratch/host" "$provider/policy-wasm/run.sh" "$provider/policy-wasm/module.json" impact "$@"; }
reject() { if "$@"; then printf 'Unexpected success: %s\n' "$*" >&2; exit 1; fi; }
prepare() {
    : > "$GITHUB_OUTPUT"
    run prepare
    TEST_SUITE_PLAN=$(sed -n 's/^plan=//p' "$GITHUB_OUTPUT")
    export TEST_SUITE_PLAN
}
export TEST_SUITES='[{"name":"one","directory":"nested workspace","coverage":false,"cargo":["--locked","--all-features"],"nextest":["-E","test(example name)"],"doctests":["--locked"]},{"name":"two","coverage":false,"cargo":["--locked"]}]'
export TEST_PHASE=full
prepare
run execute
jq -es 'length == 3 and ([.[] | select(.args[0:2]==["affected","collect"])]|length)==2
  and any(.[]; .args[0:2]==["test","--doc"])
  and any(.[]; .args | index("test(example name)"))' "$INVOCATIONS"
impact=$(sed -n 's/^impact-dir=//p' "$GITHUB_OUTPUT")
jq -e '.total == 1 and .failed == 0 and .evaluable' "$impact/one/comparison.json"
# A failing scope is authoritative, but must not prevent another scope
# from running. The failing test omitted by selection must be reported.
: > "$INVOCATIONS"
prepare
MOCK_FAIL=1 reject run execute
impact=$(sed -n 's/^impact-dir=//p' "$GITHUB_OUTPUT")
jq -e '.failed == 1 and any(.misses[]; .testName == "missed")' "$impact/one/comparison.json"
jq -e '.total == 1 and .failed == 0' "$impact/two/comparison.json"
# A dirty checkout must not execute a collector at all.
: > "$INVOCATIONS"
printf 'dirty\n' > "$repo/leaked.profraw"
prepare
reject run execute
[[ ! -s "$INVOCATIONS" ]]
rm "$repo/leaked.profraw"
TEST_SUITES='[{"name":"bad","directory":"../escape"}]' reject run prepare
TEST_SUITES='[{"name":"bad","nextest":["--message-format=json"]}]' reject run prepare
# Exercise real archive verification and shard inventory without compiling a
# second fixture here (the hosted smoke executes actual Nextest and LLVM).
export TEST_PHASE=archive TEST_ARTIFACT_GROUP=fixture TEST_SHARD_COUNT=2 TEST_ARCHIVE_ASSETS='[]'
mkdir -p "$RUNNER_TEMP/cargo-affected-install/bin"
cp "$MOCK_COLLECTOR" "$RUNNER_TEMP/cargo-affected-install/bin/cargo-affected"
prepare
run execute
archive="$RUNNER_TEMP/rust-test-archive-fixture"
jq -e '.count==2 and (.timings|keys)==["one","two"]' "$archive/manifest.json"
export GITHUB_PATH="$scratch/path"
export TEST_PHASE=shard TEST_SHARD_INDEX=3
reject run install
export TEST_SHARD_INDEX=1
run install
printf 'corrupt\n' >> "$archive/one/timings.json"
reject run install
printf 'Packaged test-impact driver: PASS\n'
