#!/usr/bin/env bash
# Real provider-local affected execution with a persistent baseline and a
# transaction-owned build directory. Never substitute a mock collector.
set -euo pipefail
provider=$(git rev-parse --show-toplevel)
revision=$(git rev-parse HEAD)
: "${RUSTC_WRAPPER:?managed compiler cache required}"
: "${RUSTUP_TOOLCHAIN:?compiler required}"
tmp=$(mktemp -d "${RUNNER_TEMP:-/tmp}/affected-selection.XXXXXXXX")
log=
trap 'rc=$?; if ((rc!=0)); then for log in "$tmp/"*.log; do [[ -f "$log" ]] && tail -70 "$log"; done; fi; rm -rf -- "$tmp"' EXIT
mode=${2:-ordinary}
case "$mode" in
    ordinary) prune_config= ;;
    prune) prune_config=',"prune-targets":true' ;;
    *) echo "usage: $0 SKILLS_CHECKOUT [ordinary|prune]" >&2; exit 2 ;;
esac
repo="$tmp/repo"
git init -q -b main "$repo"
git -C "$repo" config user.name 'Provider fixture'
git -C "$repo" config user.email ci@example.invalid
git -C "$repo" remote add origin https://github.com/codeandsolder/affected-fixture.git
mkdir -p "$repo/src" "$repo/.github/workflows" "$tmp/target"
printf '[package]\nname="affected-fixture"\nversion="0.1.0"\nedition="2024"\n[workspace]\n' >"$repo/Cargo.toml"
printf '[toolchain]\nchannel="%s"\n' "$RUSTUP_TOOLCHAIN" >"$repo/rust-toolchain.toml"
printf 'pub const fn alpha() -> u32 { 42 }\n' >"$repo/src/alpha.rs"
printf 'pub const fn beta() -> u32 { 7 }\n' >"$repo/src/beta.rs"
if [[ "$mode" == prune ]]; then
    printf 'pub mod alpha;\npub mod beta;\n' >"$repo/src/lib.rs"
    mkdir "$repo/tests"
    printf '#[test]\nfn alpha_works() { assert_eq!(affected_fixture::alpha::alpha(), 42); }\n' >"$repo/tests/alpha_case.rs"
    printf '#[test]\nfn beta_works() { assert_eq!(affected_fixture::beta::beta(), 7); }\n' >"$repo/tests/beta_case.rs"
else
cat >"$repo/src/lib.rs" <<'RS'
pub mod alpha;
pub mod beta;

#[cfg(test)]
mod tests {
    #[test]
    fn alpha_works() {
        assert_eq!(super::alpha::alpha(), 42);
    }

    #[test]
    fn beta_works() {
        assert_eq!(super::beta::beta(), 7);
    }
}
RS
fi
export CARGO_TARGET_DIR="$tmp/target" CARGO_BUILD_BUILD_DIR="$tmp/target"
(cd "$repo"; cargo generate-lockfile --offline)
git -C "$repo" add .
git -C "$repo" commit -qm base
base=$(git -C "$repo" rev-parse HEAD)
cat >"$repo/.github/workflows/ci.yml" <<YAML
name: Fixture affected tests
on:
  push:
    branches: [main]
jobs:
  rust:
    uses: codeandsolder/ci-workflows/.github/workflows/rust-sccache.yml@$revision
    with:
      test-suites: '[{"name":"affected","affected":true$prune_config,"coverage-workspace-root":"/build","doctests":["--locked"]}]'
YAML
git -C "$repo" add .
git -C "$repo" commit -qm bootstrap
(cd "$repo"; bash "$provider/scripts/local-ci.sh" "$base" main "$1" "$provider" --candidate-provider rust-sccache >"$tmp/bootstrap.log" 2>&1)
rg -q 'alpha_works' "$tmp/bootstrap.log"
rg -q 'beta_works' "$tmp/bootstrap.log"
db=$(find "$repo/.git/ci-workflows-test-impact/baselines" -name '*.db' -type f)
[[ -s "$db" && -s "$db.json" ]]
base=$(git -C "$repo" rev-parse HEAD)
printf 'pub const fn alpha() -> u32 { 40 + 2 }\n' >"$repo/src/alpha.rs"
git -C "$repo" commit -qam 'change alpha'
rm -rf -- "$tmp/target"
mkdir "$tmp/target"
(cd "$repo"; bash "$provider/scripts/local-ci.sh" "$base" main "$1" "$provider" --candidate-provider rust-sccache >"$tmp/affected.log" 2>&1)
rg -q 'Executing affected-test selection against retained baseline' "$tmp/affected.log"
rg -q '"selected":1' "$tmp/affected.log"
rg -q '"skipped":1' "$tmp/affected.log"
rg -q '"verified":true' "$tmp/affected.log"
if [[ "$mode" == prune ]]; then
    rg -q 'target pruning: discovering 2 of 3 binaries' "$tmp/affected.log"
    [[ -n $(find "$tmp/target" -type f -name 'alpha_case-*.d' -print -quit) ]]
    [[ -z $(find "$tmp/target" -type f -name 'beta_case-*.d' -print -quit) ]]
    rg 'target pruning:' "$tmp/affected.log"
else
    if rg -q 'target pruning:' "$tmp/affected.log"; then exit 1; fi
fi
rg 'Affected-test result:|alpha_works|beta_works' "$tmp/affected.log"
echo "Actual shared local runner selected one of two tests across disposable build transactions ($mode)."

