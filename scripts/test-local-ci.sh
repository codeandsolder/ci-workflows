#!/usr/bin/env bash
# Real Git and packaged WASI through the provider host adapter. No Rust
# compilation or network-dependent source tools in this fixture.
set -euo pipefail
provider=$(git rev-parse --show-toplevel)
revision=$(git rev-parse HEAD)
tmp=$(mktemp -d "${RUNNER_TEMP:-/tmp}/local-ci-fixture.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
repo="$tmp/repo"
git init -q -b main "$repo"
git -C "$repo" config user.name "CI fixture"
git -C "$repo" config user.email "ci-fixture@example.invalid"
printf 'base\n' >"$repo/README.md"
git -C "$repo" add .
git -C "$repo" commit -qm base
base=$(git -C "$repo" rev-parse HEAD)
mkdir -p "$repo/.github/workflows" "$tmp/target"
cat >"$repo/.github/workflows/unconventional.yaml" <<YAML
name: Local provider smoke
on: push
jobs:
  quality:
    uses: codeandsolder/ci-workflows/.github/workflows/source-quality.yml@$revision
  quarantine:
    runs-on: ubuntu-24.04
    steps:
      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1
        with:
          fetch-depth: 2
      - uses: codeandsolder/ci-workflows/.github/actions/cargo-release-quarantine@$revision
        with:
          base-ref: \${{ github.event.before }}
          hours: "72"
          lockfile: auto
YAML
git -C "$repo" add .
git -C "$repo" commit -qm candidate
export CARGO_TARGET_DIR="$tmp/target"
(
    cd "$repo"
    bash "$provider/scripts/local-ci.sh" "$base" main "$provider" "$provider" source-quality quarantine >"$tmp/pass.log" 2>&1 || { cat "$tmp/pass.log"; exit 1; }
    [[ $(<"$tmp/pass.log") == *'"verified":true'* ]]
    if bash "$provider/scripts/local-ci.sh" "$base" main "$provider" "$provider" strict-rust >"$tmp/missing.log" 2>&1; then
        echo 'missing mandatory operation was accepted' >&2
        exit 1
    fi
    [[ $(<"$tmp/missing.log") == *'missing required CI operation: strict-rust'* ]]
    printf 'dirty\n' >>README.md
    if bash "$provider/scripts/local-ci.sh" "$base" main "$provider" "$provider" >"$tmp/dirty.log" 2>&1; then
        echo 'dirty checkout was accepted' >&2
        exit 1
    fi
    [[ $(<"$tmp/dirty.log") == *'requires a clean committed candidate'* ]]
)
echo 'Local CI host adapter smoke passed'
