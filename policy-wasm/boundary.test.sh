#!/usr/bin/env bash
# Thin actual Wasmer boundary tests. Frozen full decision corpora execute
# natively in Rust; retain representative cross-runtime positive/negative cases.
set -euo pipefail
provider=$(cd -- "$(dirname -- "$0")" && pwd -P)
module=$(realpath "${1:-$provider/module.json}")
scratch=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/ci-boundary.XXXXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
scratch=$(cd "$scratch" && pwd -P)
run() { bash "$provider/run.sh" "$module" "$@"; }
expect() {
    local expected=$1 status=0
    shift
    "$@" > "$scratch/out" 2> "$scratch/error" || status=$?
    if [[ $status != "$expected" ]]; then cat "$scratch/out" "$scratch/error" >&2; echo "Expected status $expected, got $status" >&2; exit 1; fi
}
write_files() {
    local root=$1 entry file
    while IFS= read -r entry; do
        file=$(jq -er .key <<< "$entry")
        [[ $file != /* && $file != ../* && $file != */../* ]]
        mkdir -p "$(dirname "$root/$file")"
        jq -j '.value' <<< "$entry" > "$root/$file"
    done < <(jq -c 'to_entries[]')
}
# The frozen independent corpus is the oracle; no policy implementation is
# reproduced in the fixture.
concurrency="$provider/fixtures/concurrency.json"
jq -e '.format==1 and (.cases|length)==71 and ([.cases[]|select(.expected_errors|length==0)]|length)==29' "$concurrency"
checked=0
while IFS= read -r fixture; do
    root=$(mktemp -d "$scratch/concurrency.XXXXXXXX")
    mkdir -p "$root/.github/workflows"
    status=$(jq -r 'if .expected_errors|length==0 then 0 else 1 end' <<< "$fixture")
    checked=$((checked+1))
    jq '.files' <<< "$fixture" | write_files "$root/.github/workflows"
    expect "$status" run concurrency "$root"
    actual=$(jq -Rs '[split("\n")[]|select(startswith("- "))|ltrimstr("- ")|gsub("\\\\";"/")|sub(": invalid YAML:.*";": invalid YAML")]|sort' "$scratch/out")
    jq -e --argjson actual "$actual" '(.expected_errors|map(gsub("\\\\";"/")|sub(": invalid YAML:.*";": invalid YAML"))|sort)==$actual and (.expected_substring==null or (.expected_substring as $s|any($actual[];contains($s))))' <<< "$fixture"
done < <(jq -c '[.cases[]|select(.expected_errors|length==0)][0], [.cases[]|select(.expected_errors|length>0)][0], (.cases[]|select(.wasi_boundary==true))' "$concurrency")
[[ $checked == 4 ]]
cache="$provider/tests/golden/rust-ci-sccache.json"
jq -e '.schema==1 and (.cases|length)==48 and ([.cases[]|select(.expected|length==0)]|length)==13' "$cache"
for kind in success failure; do
    root="$scratch/cache-$kind"
    mkdir -p "$root/.github/workflows"
    if [[ $kind == success ]]; then
        fixture=$(jq -c '[.cases[]|select(.expected|length==0)][0]' "$cache")
        status=0
    else
        fixture=$(jq -c '[.cases[]|select(.expected|length>0)][0]' "$cache")
        status=1
    fi
    jq -j .workflow <<< "$fixture" > "$root/.github/workflows/ci.yml"
    jq .files <<< "$fixture" | write_files "$root"
    strict=$(jq -r '.strict_ref // ""' <<< "$fixture")
    expect "$status" run sccache "$root" "$strict" ""
    actual=$(jq -Rs '[split("\n")[]|select(startswith("- "))|ltrimstr("- ")|gsub("\\\\";"/")]|sort' "$scratch/out")
    jq -e --argjson actual "$actual" '.expected==$actual' <<< "$fixture"
done
expect 0 run sccache "$provider/.." "" codeandsolder/ci-workflows
root="$scratch/provider-checkout"
mkdir -p "$root/.github/workflows"
write_checkout() {
    local repo=$1 ref=$2 checkout=$3
    {
        printf 'jobs:\n  build:\n    steps:\n'
        if [[ $checkout == true ]]; then
            printf '      - uses: actions/checkout@1111111111111111111111111111111111111111\n        with:\n          repository: %s\n          ref: %s\n          path: provider\n' "$repo" "$ref"
        fi
        printf '      - uses: ./provider/.github/actions/setup-sccache\n      - run: cargo test --locked\n      - if: always()\n        uses: ./provider/.github/actions/finalize-sccache\n'
    } > "$root/.github/workflows/ci.yml"
}
# shellcheck disable=SC2016 # Literal Actions job contexts.
repo_context='${{ job.workflow_repository }}'
# shellcheck disable=SC2016 # Literal Actions job contexts.
ref_context='${{ job.workflow_sha }}'
write_checkout "$repo_context" "$ref_context" true
expect 0 run sccache "$root" "" codeandsolder/ci-workflows
expect 1 run sccache "$root" "" codeandsolder/consumer
expect 1 run sccache "$root" "" ""
write_checkout attacker/repo "$ref_context" true
expect 1 run sccache "$root" "" codeandsolder/ci-workflows
write_checkout "$repo_context" main true
expect 1 run sccache "$root" "" codeandsolder/ci-workflows
write_checkout "$repo_context" "$ref_context" false
expect 1 run sccache "$root" "" codeandsolder/ci-workflows
while IFS= read -r -d '' file; do
    [[ $file == "$provider/../.github/workflows/provider-ci.yml" ]] && continue
    if [[ $(<"$file") =~ uses:[[:space:]]*codeandsolder/ci-workflows/ ]]; then
        echo "Unexpected self-pin in $file" >&2
        exit 1
    fi
done < <(find "$provider/../.github/workflows" "$provider/../.github/actions" -type f \( -name '*.yml' -o -name '*.yaml' \) -print0)
# Actual checklist action exit status and mapping diagnostics.
root="$scratch/checklist"
mkdir -p "$root/.github/workflows"
template=.github/PULL_REQUEST_TEMPLATE.md
workflow=.github/workflows/pr-tags.yml
printf '## Type of change\n\n- [ ] Bug fix\n- [ ] Feature\n\n## Summary\n' > "$root/$template"
cat > "$root/$workflow" <<'YAML'
jobs:
  label:
    steps:
      - uses: actions/github-script@v9
        with:
          script: |
            const TYPE_LABELS = [
              {"text":"Bug fix","label":"bug","color":"d73a4a"},
              {"text":"Feature","label":"enhancement","color":"a2eeef"}
            ];
YAML
checklist() { run checklist-labels "$root" "$template" "$workflow" 'Type of change' TYPE_LABELS; }
expect 0 checklist
[[ $(<"$scratch/out") == *'labels match'* ]]
printf '## Type of change\n\n- [ ] Bug fix\n- [ ] Documentation\n' > "$root/$template"
expect 1 checklist
[[ $(<"$scratch/error") == *Documentation* && $(<"$scratch/error") == *Feature* ]]
printf '## Type of change\n\n- [ ] Bug fix\n- [ ] Feature\n' > "$root/$template"
cat > "$root/$workflow" <<'YAML'
jobs:
  label:
    steps:
      - with:
          script: |
            const TYPE_LABELS = [{"text":"Bug fix","label":"bug","color":"oops"}];
YAML
expect 2 checklist
[[ $(<"$scratch/error") == *'invalid label mapping entry'* ]]
# Exact clone reports, invalid config, escaping source paths, and structural
# declaration-only advisory behavior through the actual WASI JSON boundary.
clones="$provider/tests/golden/clone-policy.json"
jq -e '.schema==1 and (.cases|length)==23' "$clones"
for kind in success failure; do
    root="$scratch/clones-$kind"
    mkdir -p "$root"
    if [[ $kind == success ]]; then
        fixture=$(jq -c .cases[0] "$clones")
        status=0
    else
        fixture=$(jq -c '[.cases[]|select(has("error"))][0]' "$clones")
        status=2
    fi
    jq .files <<< "$fixture" | write_files "$root"
    if jq -e '.config != null' <<< "$fixture" >/dev/null; then jq -j .config <<< "$fixture" > "$root/.doppelscan.toml"; fi
    scan=$(jq -er .scan_root <<< "$fixture")
    mkdir -p "$root/$scan"
    scan=$(cd "$root/$scan" && pwd -P)
    production=$(jq -er .production <<< "$fixture")
    testing=$(jq -er .testing <<< "$fixture")
    jq .input <<< "$fixture" > "$scratch/raw.json"
    expect "$status" run clones "$root" "$scan" "$production" "$testing" < "$scratch/raw.json"
    if [[ $status == 0 ]]; then
        jq -e --slurpfile actual "$scratch/out" '.expected==$actual[0]' <<< "$fixture"
    fi
done
root="$scratch/clone-structured"
mkdir -p "$root/src" "$root/tests" "$scratch/outside"
printf 'fn a() {}\n' > "$root/src/a.rs"
printf 'fn t() {}\n' > "$scratch/outside/test.rs"
if ln -s "$scratch/outside/test.rs" "$root/tests/escape.rs" 2>/dev/null; then
    cat > "$scratch/raw.json" <<'JSON'
{"new":[{"tokens":150,"fingerprint":"abcdef123456","occurrences":[{"file":"tests/escape.rs","start_line":1,"end_line":1}]},{"tokens":150,"fingerprint":"abcdef123457","occurrences":[{"file":"src/a.rs","start_line":1,"end_line":1}]}],"smaller":[],"resolved":[],"summary":{"files":1,"groups":2}}
JSON
    expect 0 run clones "$root" "$root" 100 140 < "$scratch/raw.json"
    jq -e '.policy.blocking==2 and [.new[].policy_tier]==["production","production"]' "$scratch/out"
    expect 2 run clones "$root" "$scratch" 100 140 < "$scratch/raw.json"
fi
cat > "$root/src/a.rs" <<'RUST'
struct A<T> {
    first: T,
    second: T,
}
struct B {
    items: [u8; {
        2 + 3
    }],
}
fn calculate() {
    let _ = 2 + 3;
}
RUST
printf 'union U {\n a: u32,\n b: u8,\n}\n' > "$root/src/b.rs"
cat > "$scratch/raw.json" <<'JSON'
{"new":[{"tokens":150,"fingerprint":"abcdef123456","occurrences":[{"file":"src/a.rs","start_line":2,"end_line":3},{"file":"src/b.rs","start_line":2,"end_line":3}]},{"tokens":150,"fingerprint":"abcdef123457","occurrences":[{"file":"src/a.rs","start_line":2,"end_line":3},{"file":"src/a.rs","start_line":7,"end_line":7}]},{"tokens":150,"fingerprint":"abcdef123458","occurrences":[{"file":"src/a.rs","start_line":1,"end_line":3},{"file":"src/b.rs","start_line":2,"end_line":3}]},{"tokens":150,"fingerprint":"abcdef123459","policy_declaration_only":true,"occurrences":[{"file":"src/a.rs","start_line":2,"end_line":3},{"file":"src/a.rs","start_line":11,"end_line":11}]}],"smaller":[],"resolved":[],"summary":{"files":1,"groups":4}}
JSON
expect 0 run clones "$root" "$root" 100 140 < "$scratch/raw.json"
jq -e '.policy.blocking==3 and .policy.advisory==1 and .smaller[0].fingerprint=="abcdef123456" and .smaller[0].policy_declaration_only==true and all(.new[];has("policy_declaration_only")|not) and (.note|contains("structurally proven")) and .summary.groups==4 and .resolved==[]' "$scratch/out"
mandatory=$(<"$provider/../.github/workflows/clone-regression.yml")
[[ ${mandatory%%$'\npermissions:'*} == *workflow_call:* && ${mandatory%%$'\npermissions:'*} != *inputs:* && $mandatory != *CLONE_GUARD_* && $mandatory != *inputs.* ]]
scanner=$(<"$provider/../.github/scripts/run-clone-regression.sh")
[[ $scanner == *'readonly discovery=50 blocking=100 test_blocking=140'* && $scanner == *"'tests/**' '**/tests/**'"* && $scanner == *--no-config* && $scanner != *CLONE_GUARD_* && $scanner != *DOPPELSCAN_BIN* ]]
printf 'Portable WASI boundary corpus, checklist, cache trust and structured clone report: PASS\n'
