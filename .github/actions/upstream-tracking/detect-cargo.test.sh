#!/usr/bin/env bash
set -euo pipefail
here=$(cd -- "$(dirname -- "$0")" && pwd -P)
root=$(mktemp -d)
trap 'rm -rf -- "$root"' EXIT
cd "$root"
git init -q
printf 'module example.test/none\n' > go.mod
printf '[package]\n' > looks_like_Cargo.toml
git add go.mod looks_like_Cargo.toml
mkdir -p nested
printf '[package]\nname="example"\nversion="0.1.0"\n' > nested/Cargo.toml
verify() {
    : > output
    GITHUB_OUTPUT="$root/output" bash "$here/../../../policy-wasm/host.sh" detect-cargo
    [[ $(cat output) == "rust=$1" ]]
}
verify false
git add nested/Cargo.toml
verify true
printf '[workspace]\n' > Cargo.toml
git add Cargo.toml
verify true
git rm --cached -q Cargo.toml
verify true
git rm --cached -q nested/Cargo.toml
verify false
