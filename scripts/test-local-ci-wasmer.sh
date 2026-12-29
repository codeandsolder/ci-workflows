#!/usr/bin/env bash
# Drive the actual preflight adapter, scheduler, and Wasmer installer offline.
# Only the planner responses, tiny pinned asset, and its transport are fixtures.
set -euo pipefail
[[ $(uname -s)/$(uname -m) == Linux/x86_64 ]] || exit 0
provider=$(cd -- "$(dirname -- "$0")/.." && pwd)
tmp=$(mktemp -d "${RUNNER_TEMP:-/tmp}/local-ci-wasmer.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
repo="$tmp/repo"
export HOME="$tmp/home" FIXTURE="$tmp" PATH="$tmp/tools:$PATH"
mkdir -p "$repo"/{policy-wasm,scripts} "$tmp"/{home,tools,input/bin,build}
cp "$provider"/scripts/{local-ci.sh,local-ci-schedule.sh} "$repo/scripts"
version=$(sed -n 's/^version=//p' "$provider/policy-wasm/wasmer.sh")
export EXPECTED_VERSION="$version"
cat >"$tmp/input/bin/wasmer" <<'BIN'
#!/usr/bin/env bash
set -eu
[[ $1 == --version ]]
printf 'wasmer %s\n' "${FIXTURE_VERSION:-$EXPECTED_VERSION}"
BIN
chmod +x "$tmp/input/bin/wasmer"
tar -czf "$tmp/reference.tar.gz" -C "$tmp/input" bin/wasmer
raw=$(sha256sum <"$tmp/input/bin/wasmer" | cut -d' ' -f1)
archive=$(sha256sum <"$tmp/reference.tar.gz" | cut -d' ' -f1)
# Replace only the test copy's two literal Linux pins, never runtime inputs.
sed -E "/Linux\\/x86_64\\)/{s/; digest=[a-f0-9]{64}/; digest=$archive/;s/; raw_digest=[a-f0-9]{64}/; raw_digest=$raw/;}" \
    "$provider/policy-wasm/wasmer.sh" >"$repo/policy-wasm/wasmer.sh"
grep -q " digest=$archive; raw_digest=$raw " "$repo/policy-wasm/wasmer.sh"
cat >"$tmp/tools/curl" <<'CURL'
#!/usr/bin/env bash
set -eu
output=
while (($#)); do
    case "$1" in
        --output) output=$2; shift ;;
        https://*) [[ $1 == "https://github.com/wasmerio/wasmer/releases/download/v$EXPECTED_VERSION/wasmer-linux-amd64.tar.gz" ]] ;;
    esac
    shift
done
: "${output:?missing download destination}"
printf '%s\n' "$output" >>"$FIXTURE/fetches"
cp "$FIXTURE/response" "$output"
CURL
chmod +x "$tmp/tools/curl"
cat >"$repo/policy-wasm/host.sh" <<'HOST'
#!/usr/bin/env bash
set -euo pipefail
here=$(cd -- "$(dirname -- "$0")" && pwd)
case "$4" in
    plan)
        runtime=$(bash "$here/wasmer.sh")
        "$runtime" --version >&2
        jq -n --arg ref "$6" --arg base "$5" --arg branch "$7" \
            '{base:$base,head:$ref,branch:$branch,skipped:[],jobs:[range(5) | {id:("policy-"+tostring),kind:"workflow-concurrency",ref:$ref,options:{},needs:[]}]}'
        ;;
    contract)
        # Three real metadata jobs must overlap before any of them can finish.
        job=${RUNNER_TEMP##*/}
        touch "$FIXTURE/jobs/$job"
        for ((n=0; n<200; n++)); do
            peers=("$FIXTURE"/jobs/job-*)
            ((${#peers[@]} >= 3)) && break
            sleep .05
        done
        ((${#peers[@]} >= 3))
        # Call the materialized nested provider's installer using this job's
        # actual RUNNER_TEMP, just as a hosted policy command would.
        nested=${5%/.github/workflows/*}
        if [[ ${BREAK_JOB:-} == "$job" ]]; then
            printf broken >"$RUNNER_TEMP/wasmer-$EXPECTED_VERSION/bin/wasmer"
        fi
        runtime=$(bash "$nested/policy-wasm/wasmer.sh")
        [[ $runtime == "$RUNNER_TEMP/wasmer-$EXPECTED_VERSION/bin/wasmer" ]]
        [[ $("$runtime" --version) == "wasmer $EXPECTED_VERSION" ]]
        [[ $(stat -c '%h' "$runtime") == 1 ]]
        printf '%s %s\n' "$RUNNER_TEMP" "$(stat -c '%d:%i' "$runtime")" >"$FIXTURE/jobs/$job"
        printf '%s\n' '{"inputs":{"runner":"auto"},"references":{}}'
        ;;
    *) exit 2 ;;
esac
HOST
git init -q "$repo"
git -C "$repo" add .
git -C "$repo" -c user.name=Fixture -c user.email=fixture@example.invalid commit -qm fixture
head=$(git -C "$repo" rev-parse HEAD)
reset_case() {
    rm -rf -- "$tmp/jobs"
    mkdir "$tmp/jobs"
    : >"$tmp/fetches"
    cp "$tmp/reference.tar.gz" "$tmp/response"
}
run_plan() (
    cd "$repo"
    CARGO_TARGET_DIR="$tmp/build/target" CARGO_BUILD_JOBS=3 \
        bash scripts/local-ci.sh "$head" main "$repo" "$repo" --preflight workflow-concurrency
)
passed() {
    run_plan >"$tmp/output" 2>&1 || { cat "$tmp/output" >&2; return 1; }
    grep -q 'Local CI invocation preflight passed' "$tmp/output"
    [[ $(wc -l <"$tmp/fetches") == "$1" ]]
    [[ $(cat "$tmp"/jobs/job-* | awk '{print $1}' | sort -u | wc -l) == 5 ]]
    # Only simultaneously live inode numbers must differ: completed private
    # copies are reclaimed promptly and the filesystem may reuse their inodes.
    [[ $(cat "$tmp"/jobs/job-{0,1,2} | awk '{print $2}' | sort -u | wc -l) == 3 ]]
}
rejected() {
    if run_plan >"$tmp/output" 2>&1; then echo 'invalid input unexpectedly passed' >&2; return 1; fi
    grep -q "$1" "$tmp/output"
    ! grep -q 'Local CI invocation preflight passed' "$tmp/output"
}
cleaned() { [[ -z $(find "$tmp/build" -mindepth 1 -print -quit) ]]; }
reset_case
passed 1
cleaned
echo 'cold: 1 archive fetch, 5 private job directories and unlinked executables'
home_bin="$HOME/tools/wasmer-$version/bin/wasmer"
mkdir -p "${home_bin%/*}"
cp "$tmp/input/bin/wasmer" "$home_bin"
reset_case
passed 0
cleaned
cmp "$tmp/input/bin/wasmer" "$home_bin"
echo 'warm: 0 fetches, 5 isolated jobs, installed file unchanged'
reset_case
printf truncated >"$tmp/response"
export BREAK_JOB=job-0
rejected 'checksum mismatch'
unset BREAK_JOB
[[ $(wc -l <"$tmp/fetches") == 1 && -s $tmp/jobs/job-1 && -s $tmp/jobs/job-2 ]]
cleaned
cmp "$tmp/input/bin/wasmer" "$home_bin"
echo 'concurrent corruption: corrupt job rejected, healthy siblings unaffected'
reset_case
export FIXTURE_VERSION=bad
rejected 'unexpected Wasmer version'
unset FIXTURE_VERSION
[[ ! -s $tmp/fetches && -z $(find "$tmp/jobs" -type f -print -quit) ]]
cleaned
reset_case
# This lies about its version and records any accidental execution.
printf '#!/bin/sh\ntouch "%s"\necho "wasmer %s"\n' "$tmp/executed-bad" "$version" >"$home_bin"
rejected 'binary checksum mismatch'
[[ ! -e $tmp/executed-bad && ! -s $tmp/fetches && -z $(find "$tmp/jobs" -type f -print -quit) ]]
cleaned
reset_case
rm "$home_bin"
printf truncated >"$tmp/response"
rejected 'checksum mismatch'
[[ $(wc -l <"$tmp/fetches") == 1 && -z $(find "$tmp/jobs" -type f -print -quit) ]]
cleaned
echo 'bad installed digest and truncated download: no jobs launched or residue'
reset_case
cp "$tmp/input/bin/wasmer" "$home_bin"
hosted="$tmp/hosted"
mkdir "$hosted"
runtime=$(RUNNER_TEMP="$hosted" bash "$repo/policy-wasm/wasmer.sh")
[[ $runtime == "$hosted/wasmer-$version/bin/wasmer" && $(wc -l <"$tmp/fetches") == 1 ]]
cmp "$home_bin" "$runtime"
echo 'default hosted install: private pinned fetch unchanged'
# A platform without a pinned raw binary must not trust an installation,
# even if its self-written marker and version look convincing.
sed -i "s/; raw_digest=$raw ;;/; raw_digest= ;;/" "$repo/policy-wasm/wasmer.sh"
git -C "$repo" add policy-wasm/wasmer.sh
git -C "$repo" -c user.name=Fixture -c user.email=fixture@example.invalid commit -qm archive-only-pin
head=$(git -C "$repo" rev-parse HEAD)
reset_case
passed 1
cleaned
echo 'archive-only platform: installed copy ignored; 1 verified fetch, 5 jobs'
