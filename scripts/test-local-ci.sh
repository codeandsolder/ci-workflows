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
    #[test]
    #[ignore = "fixture exercises explicit native-reference selection"]
    fn native_reference() {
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
    fn instrumented_nested_scope_runs() {
        assert_eq!(super::doubled(21), 42);
    }
}
RS
# A maintained fork can inherit invalid source. The scoped caller must ignore
# this untouched upstream shader but still validate its own downstream shader.
printf 'not a WGSL shader\n' >"$repo/src/inherited.wgsl"
export CARGO_TARGET_DIR="$tmp/target" CARGO_BUILD_BUILD_DIR="$tmp/target"
(cd "$repo"; cargo generate-lockfile --offline)
(cd "$repo/tools/nested"; cargo generate-lockfile --offline)
git -C "$repo" add .
git -C "$repo" commit -qm base
base=$(git -C "$repo" rev-parse HEAD)
cat >"$repo/src/fixture.wgsl" <<'WGSL'
@compute @workgroup_size(1)
fn main() {}
WGSL
mkdir -p "$repo/.github/workflows"
cat >"$repo/.github/workflows/unconventional.yaml" <<YAML
name: Local provider smoke
on:
  push:
    branches: [main]
  pull_request:
  merge_group:
concurrency:
  group: \${{ github.workflow }}-\${{ github.event.pull_request.number || github.ref }}
  cancel-in-progress: true
permissions:
  contents: read
jobs:
  rust:
    uses: codeandsolder/ci-workflows/.github/workflows/rust-sccache.yml@$revision
    with:
      strict-suites: '[{"name":"root"},{"name":"root-lib","cargo":["--locked","--lib"]},{"name":"nested","directory":"tools/nested","cargo":["--locked","--lib"]}]'
      reference-input-cache-glob: README.md
      prepare-command: cat >/dev/null; exit 0
      test-suites: '[{"name":"instrumented-nested","directory":"tools/nested","cargo":["--locked","--lib"]}]'
      plain-test-suites: '[{"name":"full","cargo":["--locked","--lib"],"ignored-filter":"test(=tests::native_reference)"}]'
      command: cargo doc --locked --no-deps
  rust-second:
    uses: codeandsolder/ci-workflows/.github/workflows/rust-sccache.yml@$revision
    with:
      runner: ubuntu-26.04
      rust-components: "clippy rustfmt"
      dependency-directories: '["."]'
      command: test "\$SCCACHE_BIN" = "\$RUSTC_WRAPPER"; echo second-native-job-executed
      changed-commands: '[{"name":"scope","paths":["README.md"],"command":"echo scoped-native-job-executed"}]'
  gate:
    if: \${{ !cancelled() }}
    needs: [rust, rust-second]
    uses: codeandsolder/ci-workflows/.github/workflows/merge-gate.yml@$revision
    with:
      needs-json: \${{ toJSON(needs) }}
      expected-results: '[["rust","success"],["rust-second","success"]]'
  quality:
    uses: codeandsolder/ci-workflows/.github/workflows/source-quality.yml@$revision
    with:
      upstream-baseline: $base
      clone-regression: true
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
    # A nested crate outside all configured Rust compilation scopes is still
    # subject to the repository-wide edition gate, before any job is launched.
    candidate=$(git rev-parse HEAD)
    mkdir -p unselected/legacy
    printf '[package]\nname = "old-fixture"\nversion = "0.1.0"\nedition = "2021"\n' > unselected/legacy/Cargo.toml
    git add unselected/legacy/Cargo.toml
    git commit -qm 'older unselected crate'
    if bash "$provider/scripts/local-ci.sh" "$base" main "$skills_repo" "$provider" --candidate-provider rust-sccache >"$tmp/edition-reject.log" 2>&1; then
        echo 'unselected Rust 2021 package was accepted' >&2
        exit 1
    fi
    [[ $(<"$tmp/edition-reject.log") == *'unselected/legacy/Cargo.toml: effective Rust edition 2021; required 2024'* ]]
    [[ $(<"$tmp/edition-reject.log") != *'local CI: rust (rust-sccache)'* ]]
    git reset --hard "$candidate"
    # Exact same invocation and contract resolution, without execution or
    # a receipt which could be mistaken for successful compilation.
    bash "$provider/scripts/local-ci.sh" "$base" main "$skills_repo" "$provider" --candidate-provider --native-context "$tmp/preflight.json" --preflight source-quality quarantine rust-sccache merge-gate >"$tmp/preflight.log" 2>&1 || { cat "$tmp/preflight.log"; exit 1; }
    [[ $(<"$tmp/preflight.log") == *'Local CI invocation preflight passed.'* ]]
    [[ $(<"$tmp/preflight.log") != *'"verified":true'* ]]
    [[ $(<"$tmp/preflight.log") != *'second-native-job-executed'* ]]
    [[ ! -e "$tmp/preflight.json" && ! -e "$CARGO_TARGET_DIR/debug" ]]
    if RUSTUP_TOOLCHAIN=nightly-2000-01-01 bash "$provider/scripts/local-ci.sh" "$base" main "$skills_repo" "$provider" --candidate-provider --preflight rust-sccache >"$tmp/wrong-compiler.log" 2>&1; then
        echo 'wrong compiler accepted' >&2
        exit 1
    fi
    [[ $(<"$tmp/wrong-compiler.log") == *'local compiler disagrees with exact candidate pin'* ]]
    bash "$provider/scripts/local-ci.sh" "$base" main "$skills_repo" "$provider" --candidate-provider --native-context "$tmp/context.json" source-quality quarantine rust-sccache merge-gate >"$tmp/pass.log" 2>&1 || { cat "$tmp/pass.log"; exit 1; }
    [[ $(<"$tmp/pass.log") == *'"verified":true'* ]]
    [[ $(<"$tmp/pass.log") == *"Downstream sources relative to $base"* ]]
    [[ $(<"$tmp/pass.log") == *'tests::answer'* ]]
    [[ $(<"$tmp/pass.log") == *'tests::native_reference'* ]]
    [[ $(<"$tmp/pass.log") == *'instrumented_nested_scope_runs'* ]]
    [[ $(<"$tmp/preflight.log") != *'instrumented_nested_scope_runs'* ]]
    [[ $(<"$tmp/pass.log") == *'Timing: native test compile '* ]]
    [[ $(<"$tmp/pass.log") == *'Timing: native test ordinary '* ]]
    [[ $(<"$tmp/pass.log") == *'Timing: native test ignored '* ]]
    [[ $(<"$tmp/pass.log") == *'Generated '* ]]
    [[ $(<"$tmp/pass.log") == *'second-native-job-executed'* ]]
    [[ $(<"$tmp/pass.log") == *'scoped-native-job-executed'* ]]
    [[ $(<"$tmp/pass.log") == *'Merge gate: all 2 dependency results match'* ]]
    [[ $(<"$tmp/pass.log") == *'clone-regression: '* ]]
    [[ $(<"$tmp/pass.log") == *'Strict Rust compile: root-lib'* ]]
    [[ $(<"$tmp/pass.log") == *'Strict Rust compile: nested'* ]]
    # shellcheck disable=SC2016 # literal Markdown backticks
    [[ $(<"$tmp/pass.log") == *'Workspace: `tools/nested`'* ]]
    jq -e --arg head "$(git rev-parse HEAD)" --arg base "$base" --arg compiler "$RUSTUP_TOOLCHAIN" --arg target "$CARGO_TARGET_DIR" '
        .head==$head and .base==$base and .branch=="main" and .compiler==$compiler and
        .rustflags=="-C target-cpu=x86-64-v2" and .target_dir==$target and .build_dir==$target
    ' "$tmp/context.json"
    # The focused test should reuse the already compiled test executable.
    RUSTFLAGS="$(jq -er .rustflags "$tmp/context.json")" cargo test --locked --message-format=json --lib >"$tmp/focused.jsonl"
    jq -se 'any(.[]; .reason=="compiler-artifact" and .profile.test==true and .target.name=="local_ci_fixture" and .fresh==true)' < <(sed -n '/^{"reason":/p' "$tmp/focused.jsonl")
    test ! -e .rust-skills2-gate
    if bash "$provider/scripts/local-ci.sh" "$base" main "$skills_repo" "$provider" --candidate-provider strict-rust >"$tmp/missing.log" 2>&1; then
        echo 'missing mandatory operation was accepted' >&2
        exit 1
    fi
    [[ $(<"$tmp/missing.log") == *'missing required CI operation: strict-rust'* ]]
    # A scoped-only operation with unchanged inputs must succeed without
    # executing its command; the same workflow is present in both commits.
    cat >.github/workflows/unconventional.yaml <<YAML
name: Path-scoped native operation
on:
  push:
    branches: [main]
concurrency:
  group: \${{ github.workflow }}-\${{ github.ref }}
  cancel-in-progress: true
jobs:
  rust:
    uses: codeandsolder/ci-workflows/.github/workflows/rust-sccache.yml@$revision
    with:
      changed-commands: '[{"name":"scope","paths":["src"],"command":"exit 37"}]'
YAML
    git add .github/workflows/unconventional.yaml
    git commit -qm scoped-workflow
    scoped_base=$(git rev-parse HEAD)
    printf 'unrelated\n' >>README.md
    git add README.md
    git commit -qm scoped-docs
    bash "$provider/scripts/local-ci.sh" "$scoped_base" main "$skills_repo" "$provider" --candidate-provider rust-sccache >"$tmp/scoped-skip.log" 2>&1 || { cat "$tmp/scoped-skip.log"; exit 1; }
    [[ $(<"$tmp/scoped-skip.log") == *'Path-scoped validation [scope]: unchanged contract'* ]]
    # Distinct native configurations cannot produce one focused context.
    cat >.github/workflows/unconventional.yaml <<YAML
name: Conflicting native context
on:
  push:
    branches: [main]
concurrency:
  group: \${{ github.workflow }}-\${{ github.ref }}
  cancel-in-progress: true
jobs:
  first:
    uses: codeandsolder/ci-workflows/.github/workflows/rust-sccache.yml@$revision
    with:
      rustflags: '-C target-cpu=x86-64-v2'
      command: echo first
  second:
    uses: codeandsolder/ci-workflows/.github/workflows/rust-sccache.yml@$revision
    with:
      rustflags: '-C target-cpu=x86-64'
      command: echo second
YAML
    git add .github/workflows/unconventional.yaml
    git commit -qm conflicting
    if bash "$provider/scripts/local-ci.sh" "$base" main "$skills_repo" "$provider" --candidate-provider --native-context "$tmp/conflict.json" rust-sccache >"$tmp/conflict.log" 2>&1; then
        echo 'conflicting native contexts accepted' >&2
        exit 1
    fi
    [[ $(<"$tmp/conflict.log") == *'conflicting routine native build contexts'* ]]
    test ! -e "$tmp/conflict.json"
    if bash "$provider/scripts/local-ci.sh" "$base" main "$skills_repo" "$provider" --candidate-provider --native-context "$tmp/conflict-preflight.json" --preflight rust-sccache >"$tmp/conflict-preflight.log" 2>&1; then
        echo 'conflicting native contexts accepted by preflight' >&2
        exit 1
    fi
    [[ $(<"$tmp/conflict-preflight.log") == *'conflicting routine native build contexts'* ]]
    test ! -e "$tmp/conflict-preflight.json"
    printf 'dirty\n' >>README.md
    if bash "$provider/scripts/local-ci.sh" "$base" main "$skills_repo" "$provider" --candidate-provider >"$tmp/dirty.log" 2>&1; then
        echo 'dirty checkout was accepted' >&2
        exit 1
    fi
    [[ $(<"$tmp/dirty.log") == *'requires a clean committed candidate'* ]]
    [[ $(<"$tmp/dirty.log") == *' M README.md'* ]]
    git restore README.md
    # A job can leave artifacts after all its own checks pass. The adapter
    # must identify the paths and withhold the verified native context.
    cat >.github/workflows/unconventional.yaml <<YAML
name: Dirty native job
on:
  push:
    branches: [main]
concurrency:
  group: \${{ github.workflow }}-\${{ github.ref }}
  cancel-in-progress: true
jobs:
  rust:
    uses: codeandsolder/ci-workflows/.github/workflows/rust-sccache.yml@$revision
    with:
      command: printf 'artifact' > 'unexpected artifact.log'
YAML
    git add .github/workflows/unconventional.yaml
    git commit -qm dirty-job
    if bash "$provider/scripts/local-ci.sh" "$base" main "$skills_repo" "$provider" --candidate-provider --native-context "$tmp/dirty-job.json" rust-sccache >"$tmp/dirty-job.log" 2>&1; then
        echo 'job that produced an untracked artifact was accepted' >&2
        exit 1
    fi
    [[ $(<"$tmp/dirty-job.log") == *'requires a clean committed candidate'* ]]
    [[ $(<"$tmp/dirty-job.log") == *'unexpected artifact.log'* ]]
    test ! -e "$tmp/dirty-job.json"
)
echo 'Local CI host adapter smoke passed'
