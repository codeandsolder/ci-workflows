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
mkdir -p a/src b/src .github
printf '[workspace]\nmembers=["a","b"]\nresolver="3"\n' > Cargo.toml
printf '[package]\nname="alpha"\nversion="0.0.1"\nedition="2024"\n' > a/Cargo.toml
printf '[package]\nname="beta"\nversion="0.0.1"\nedition="2024"\n[dependencies]\nalpha={path="../a"}\n' > b/Cargo.toml
printf 'pub fn answer() -> u32 { 1 }\n' > a/src/lib.rs
printf 'pub fn answer() -> u32 { alpha::answer() }\n' > b/src/lib.rs
printf 'Docs\n' > README.md
cat > .github/cargo-affected.json <<'JSON'
{"full_paths":["Cargo.toml","Cargo.lock"],"full_prefixes":[".cargo"],"ignored_paths":["README.md"],"ignored_prefixes":["docs"],"triggers":[{"flag":"check_schema","prefixes":["schema"],"packages":["beta"]}],"matrices":{"full":{"include":[{"os":"all"}]},"partial":{"include":[{"os":"linux"}]}}}
JSON
commit() { git add -A; git commit -qm "$1"; git rev-parse HEAD; }
plan() {
    : > "$scratch/outputs"
    bash "$here/cargo-affected.sh" plan "$module" "$repo" .github/cargo-affected.json "$@" "$scratch/outputs"
}
expect() {
    # GitHub outputs must encode the exact JSON value, with no truncation.
    [[ $(awk -v key="$1=$2" '$0==key {print; exit}' "$scratch/outputs") == "$1=$2" ]]
}
reject() { if "$@" >/dev/null 2>&1; then echo "Unexpected success: $*" >&2; exit 1; fi; }
base=$(commit initial)
printf 'pub fn answer() -> u32 { 2 }\n' > a/src/lib.rs
head=$(commit dependency)
plan pull_request "$base" "$head"
expect affected_packages '["alpha","beta"]'
expect run_full false
expect extra_flags '{"check_schema":false}'
expect test_matrix '{"include":[{"os":"linux"}]}'
base=$head
printf 'Updated docs\n' > README.md
head=$(commit docs)
plan pull_request "$base" "$head"
expect affected_packages '[]'
expect has_code false
base=$head
mkdir schema
printf 'package example:test;\n' > schema/plugin.wit
head=$(commit schema)
plan pull_request "$base" "$head"
expect affected_packages '["beta"]'
expect extra_flags '{"check_schema":true}'
base=$head
printf 'Potential build input\n' > unknown-root.dat
head=$(commit unknown)
plan pull_request "$base" "$head"
expect affected_packages '["alpha","beta"]'
expect run_full true
plan workflow_dispatch '' ''
expect run_full true
expect extra_flags '{"check_schema":true}'
expect test_matrix '{"include":[{"os":"all"}]}'
printf 'regular file' > mode-change.dat
base=$(commit mode)
blob=$(printf 'a/src/lib.rs' | git hash-object -w --stdin)
git update-index --add --cacheinfo "120000,$blob,mode-change.dat"
git commit -qm 'type-only change'
head=$(git rev-parse HEAD)
plan pull_request "$base" "$head"
expect run_full true
reject bash "$here/cargo-affected.sh" plan "$module" "$repo" '../outside.json' pull_request "$base" "$head" "$scratch/outputs"
# Exercise exact argv expansion on real Cargo without compiling outside managed sccache.
bash "$here/cargo-affected.sh" run "$module" "$repo" '["alpha","beta"]' \
    "$(jq -cn --arg target "$scratch/build space" '["cargo","check","--offline","--target-dir",$target]')"
reject bash "$here/cargo-affected.sh" run "$module" "$repo" '["--workspace"]' '["cargo","test"]'
echo 'Real Git/Cargo scope, mode-only changes, GitHub outputs, and exact Cargo execution passed.'
