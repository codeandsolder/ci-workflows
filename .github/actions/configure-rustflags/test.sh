#!/usr/bin/env bash
# Exercise actual Cargo target semantics, not just emitted strings.
set -euo pipefail
here=$(cd -- "$(dirname -- "$0")" && pwd)
resolve="$here/resolve.sh"
: "${RUSTC_WRAPPER:?configured compiler cache required}"
unset RUSTFLAGS CARGO_ENCODED_RUSTFLAGS CARGO_BUILD_RUSTFLAGS CARGO_BUILD_TARGET
while IFS= read -r name; do
    case "$name" in CARGO_TARGET_*_RUSTFLAGS) unset "$name";; esac
done < <(compgen -e)
[[ $(bash "$resolve" auto x86_64-unknown-linux-gnu) == 'CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS=-C target-cpu=x86-64-v2' ]]
[[ $(bash "$resolve" auto aarch64-unknown-linux-gnu) == '' ]]
[[ $(bash "$resolve" cargo x86_64-unknown-linux-gnu) == '' ]]
[[ $(bash "$resolve" '' x86_64-unknown-linux-gnu) == 'RUSTFLAGS=' ]]
[[ $(bash "$resolve" '-C target-feature=+simd128' x86_64-unknown-linux-gnu) == 'RUSTFLAGS=-C target-feature=+simd128' ]]
[[ $(CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS='-C target-cpu=x86-64-v3' bash "$resolve" auto x86_64-unknown-linux-gnu) == 'CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS=-C target-cpu=x86-64-v3' ]]
if RUSTFLAGS='' bash "$resolve" auto x86_64-unknown-linux-gnu; then exit 1; fi
if CARGO_ENCODED_RUSTFLAGS='' bash "$resolve" '-D warnings' x86_64-unknown-linux-gnu; then exit 1; fi
scratch=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/rustflags-contract.XXXXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
cd "$scratch"
mkdir -p src .cargo
cat > Cargo.toml <<'TOML'
[package]
name = "ci-rustflags-contract"
version = "0.0.0"
edition = "2024"
TOML
cat > .cargo/config.toml <<'TOML'
[target.wasm32-unknown-unknown]
rustflags = ["-C", "target-feature=+simd128"]
TOML
cat > src/lib.rs <<'RUST'
#![no_std]
#[cfg(all(target_arch = "x86_64", not(target_feature = "sse4.2")))]
compile_error!("native x86-64-v2 default was not applied");
#[cfg(all(target_arch = "wasm32", not(target_feature = "simd128")))]
compile_error!("Cargo's WASM target flags were lost");
pub fn square(x: u32) -> u32 { x.wrapping_mul(x) }
RUST
host=$(rustc -vV | sed -n 's/^host: //p')
assignment=$(bash "$resolve" auto "$host")
if [[ -n "$assignment" ]]; then export "${assignment?}"; fi
export CARGO_TARGET_DIR="$scratch/target"
export CARGO_INCREMENTAL=0
cargo generate-lockfile --offline
cargo check --locked --offline
cargo check --locked --offline --target "$host"
cargo check --locked --offline --target wasm32-unknown-unknown
echo 'Native and foreign target flags preserved: PASS'
