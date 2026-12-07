#!/usr/bin/env bash
set -euo pipefail
here=$(cd -- "$(dirname -- "$0")" && pwd -P)
module=$(realpath "${1:-$here/module.json}")
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
repo="$scratch/repo"
git init -qb main "$repo"
cd "$repo"
git config user.name 'CI fixture'
git config user.email ci-fixture@example.invalid
git config commit.gpgsign false
printf 'test\n' > README.md
printf '[toolchain]\nchannel="nightly-2026-11-26"\n' > rust-toolchain.toml
git add .
git commit -qm base
base=$(git rev-parse HEAD)
sha=$(printf '%040d' 0 | tr 0 a)
mkdir -p .github/workflows
cat > .github/workflows/unconventional.yaml <<YAML
name: CI
on: push
jobs:
  policy:
    uses: codeandsolder/ci-workflows/.github/workflows/workflow-concurrency.yml@$sha
YAML
git add .
git commit -qm workflow
head=$(git rev-parse HEAD)
printf 'invalid dirty workflow\n' > .github/workflows/unconventional.yaml
planner() { bash "$here/host.sh" --module "$module" ci-plan "$@"; }
reject() { if "$@" >/dev/null 2>&1; then echo "Unexpected success: $*" >&2; exit 1; fi; }
planner plan "$base" "$head" main > "$scratch/plan.json"
jq -e --arg sha "$sha" '.jobs|length==1 and .[0].ref==$sha' "$scratch/plan.json" >/dev/null
jq -c '{plan:.,base,head,compiler:"nightly-2026-11-26",results:{(.jobs[0].id):true}}' "$scratch/plan.json" > "$scratch/report.json"
planner verify "$scratch/report.json" | jq -e '.verified' >/dev/null
for edit in '.results={}' '.results|=map_values(false)' '.plan.jobs=[]' '.plan.jobs[0].ref="dddddddddddddddddddddddddddddddddddddddd"' '.head=.base' '.compiler="nightly-2026-11-23"'; do
    jq "$edit" "$scratch/report.json" > "$scratch/invalid.json"
    reject planner verify "$scratch/invalid.json"
done
git tag -am annotation baseline "$base"
reject planner plan "$(git rev-parse baseline)" "$head" main
reject planner plan "$head" "$base" main
reject planner plan "$base" "$head" 'invalid branch'
printf '\377\376' > .github/workflows/unconventional.yaml
git add .
git commit -qm invalid
reject planner plan "$base" "$(git rev-parse HEAD)" main
git restore --source="$head" .github/workflows/unconventional.yaml
rm rust-toolchain.toml
ln -s README.md rust-toolchain.toml
git add .
git commit -qm symlink
reject planner plan "$base" "$(git rev-parse HEAD)" main
cat > "$scratch/workflow.yml" <<YAML
on:
  workflow_call:
    inputs:
      gate:
        type: boolean
        default: true
      hours:
        type: number
        default: 72
      command:
        type: string
        required: true
jobs:
  test:
    uses: codeandsolder/ci-workflows/.github/workflows/rust-sccache.yml@$sha
YAML
planner contract "$scratch/workflow.yml" '{"command":"cargo test","gate":"false"}' | jq -e --arg sha "$sha" '.inputs=={"command":"cargo test","gate":false,"hours":72} and .references["codeandsolder/ci-workflows/.github/workflows/rust-sccache.yml"]==$sha' >/dev/null
for args in '{"command":"cargo test","gate":"off"}' '{"command":"cargo test","unknown":"x"}' '{}'; do
    reject planner contract "$scratch/workflow.yml" "$args"
done
cat > "$scratch/checkout.yml" <<YAML
on: workflow_call
jobs:
  rust:
    runs-on: ubuntu-24.04
    steps:
      - uses: actions/checkout@$sha
        with:
          repository: codeandsolder/rust-skills2
          ref: $sha
          path: .rust-skills2-gate
YAML
planner contract "$scratch/checkout.yml" '{}' | jq -e --arg sha "$sha" '.checkouts=={".rust-skills2-gate":{"repository":"codeandsolder/rust-skills2","revision":$sha}}' >/dev/null
sed "s/ref: $sha/ref: main/" "$scratch/checkout.yml" > "$scratch/invalid.yml"
reject planner contract "$scratch/invalid.yml" '{}'
sed 's/path: .rust-skills2-gate/path: ..\/policy/' "$scratch/checkout.yml" > "$scratch/invalid.yml"
reject planner contract "$scratch/invalid.yml" '{}'
printf '      - uses: actions/checkout@%s\n        with:\n          repository: codeandsolder/rust-skills2\n          ref: bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\n          path: .rust-skills2-gate\n' "$sha" >> "$scratch/checkout.yml"
reject planner contract "$scratch/checkout.yml" '{}'
echo 'Immutable CI planning, evidence verification, and typed workflow contracts passed.'
