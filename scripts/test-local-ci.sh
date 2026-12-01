#!/usr/bin/env bash
# Real Git and packaged WASI through the provider host adapter, including
# integrated strict scopes and native Rust commands through mandatory sccache.
set -euo pipefail
provider=$(git rev-parse --show-toplevel)
revision=$(git rev-parse HEAD)
: "${RUSTC_WRAPPER:?managed compiler cache required for the native smoke}"
: "${RUSTUP_TOOLCHAIN:?provider compiler required}"
tmp=$(mktemp -d "${RUNNER_TEMP:-/tmp}/local-ci-fixture.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
repo="$tmp/repo"
test_suites=false
if [[ ${1-} == --test-suites ]]; then test_suites=true; shift; fi
[[ $# -le 1 ]] || { echo "usage: $0 [--test-suites] [SKILLS_MIRROR]" >&2; exit 2; }
skills_repo=${1:-"$tmp/skills"}
if [[ $# == 0 ]]; then
    git init -q "$skills_repo"
    git -C "$skills_repo" remote add origin https://github.com/codeandsolder/rust-skills2.git
fi
git init -q -b main "$repo"
git -C "$repo" config user.name "CI fixture"
git -C "$repo" config user.email ci-fixture@example.invalid
git -C "$repo" remote add origin https://github.com/codeandsolder/local-ci-fixture.git
printf 'base\n' >"$repo/README.md"
mkdir -p "$repo/src" "$tmp/target" "$repo/tools/nested/src"
printf '[package]\nname = "local-ci-fixture"\nversion = "0.1.0"\nedition = "2024"\npublish = false\n' >"$repo/Cargo.toml"
printf '[toolchain]\nchannel = "%s"\n' "$RUSTUP_TOOLCHAIN" >"$repo/rust-toolchain.toml"
cat >"$repo/src/lib.rs" <<'RS'
/// Return the fixture answer.
#[must_use = "the return value is the answer"]
pub const fn answer() -> u32 {
    42
}

#[cfg(test)]
mod tests {
    #[test]
    fn answer() {
        assert_eq!(super::answer(), 42);
    }
}
RS
printf '[package]\nname = "local-ci-nested"\nversion = "0.1.0"\nedition = "2024"\npublish = false\n[workspace]\n' >"$repo/tools/nested/Cargo.toml"
cat >"$repo/tools/nested/src/lib.rs" <<'RS'
/// A separate workspace exercising the selected library target.
#[must_use = "the return value is the result"]
pub const fn doubled(x: u32) -> u32 {
    x.wrapping_mul(2)
}

#[cfg(test)]
mod tests {
    #[test]
    fn doubles() {
        assert_eq!(super::doubled(21), 42);
    }
}
RS
export CARGO_TARGET_DIR="$tmp/target"
(cd "$repo"; cargo generate-lockfile --offline)
(cd "$repo/tools/nested"; cargo generate-lockfile --offline)
git -C "$repo" add .
git -C "$repo" commit -qm base
base=$(git -C "$repo" rev-parse HEAD)
mkdir -p "$repo/.github/workflows"
if [[ "$test_suites" == true ]]; then
    # YAML literal is supplied by printf, rather than evaluating expressions.
    suite_inputs=$(printf "      test-suites: '%s'\n      rust-components: rustfmt\n      rust-targets: wasm32-wasip1" '[{"name":"root","doctests":["--locked"]},{"name":"nested","directory":"tools/nested","coverage":false}]')
    test_command="        cargo doc --locked --no-deps"
else
    suite_inputs=""
    test_command=$(printf "        cargo test --locked\n        cargo doc --locked --no-deps")
fi
cat >"$repo/.github/workflows/unconventional.yaml" <<YAML
name: Local provider smoke
on:
  push:
    branches: [main]
  pull_request:
  merge_group:
concurrency:
  group: \${{ github.workflow }}-\${{ github.event.pull_request.number || github.ref }}
  cancel-in-progress: \${{ github.event_name == 'pull_request' }}
permissions:
  contents: read
jobs:
  rust:
    uses: codeandsolder/ci-workflows/.github/workflows/rust-sccache.yml@$revision
    with:
      strict-suites: '[{"name":"root"},{"name":"root-lib","cargo":["--locked","--lib"]},{"name":"nested","directory":"tools/nested","cargo":["--locked","--lib"]}]'
      prepare-command: cat >/dev/null; exit 0
$suite_inputs
      command: |
$test_command
  rust-second:
    uses: codeandsolder/ci-workflows/.github/workflows/rust-sccache.yml@$revision
    with:
      dependency-directories: '["."]'
      command: echo second-native-job-executed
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
(
    cd "$repo"
    bash "$provider/scripts/local-ci.sh" "$base" main "$skills_repo" "$provider" source-quality quarantine rust-sccache >"$tmp/pass.log" 2>&1 || { cat "$tmp/pass.log"; exit 1; }
    [[ $(<"$tmp/pass.log") == *'"verified":true'* ]]
    if [[ "$test_suites" == true ]]; then
        [[ $(<"$tmp/pass.log") == *'Executing test scope: root'* ]]
        [[ $(<"$tmp/pass.log") == *'Executing test scope: nested'* ]]
        [[ $(<"$tmp/pass.log") == *'Full Nextest: 1 completed tests, 0 failures.'* ]]
        [[ $(<"$tmp/pass.log") == *'| Lines |'* ]]
        [[ $(<"$tmp/pass.log") != *'Coverage execution did not complete successfully'* ]]
    else
        [[ $(<"$tmp/pass.log") == *'test tests::answer ... ok'* ]]
    fi
    [[ $(<"$tmp/pass.log") == *'Generated '* ]]
    [[ $(<"$tmp/pass.log") == *'second-native-job-executed'* ]]
    [[ $(<"$tmp/pass.log") == *'Strict Rust compile: root-lib'* ]]
    [[ $(<"$tmp/pass.log") == *'Strict Rust compile: nested'* ]]
    [[ $(<"$tmp/pass.log") == *'Workspace: `tools/nested`'* ]]
    test ! -e .rust-skills2-gate
    if bash "$provider/scripts/local-ci.sh" "$base" main "$skills_repo" "$provider" strict-rust >"$tmp/missing.log" 2>&1; then
        echo 'missing mandatory operation was accepted' >&2
        exit 1
    fi
    [[ $(<"$tmp/missing.log") == *'missing required CI operation: strict-rust'* ]]
    printf 'dirty\n' >>README.md
    if bash "$provider/scripts/local-ci.sh" "$base" main "$skills_repo" "$provider" >"$tmp/dirty.log" 2>&1; then
        echo 'dirty checkout was accepted' >&2
        exit 1
    fi
    [[ $(<"$tmp/dirty.log") == *'requires a clean committed candidate'* ]]
)
echo 'Local CI host adapter smoke passed'
