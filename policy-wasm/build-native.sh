#!/usr/bin/env bash
# Static native distribution, built through the mandatory managed Cargo cache.
set -euo pipefail
[[ $# == 1 && $1 == /* ]] || { echo 'usage: build-native.sh ABSOLUTE_TARGET_DIR' >&2; exit 2; }
root=$(cd -- "$(dirname -- "$0")" && pwd -P)
cargo --config 'build.rustflags=["-Zlocation-detail=none","-Cstrip=symbols","-Clinker=rust-lld"]' \
    build --manifest-path "$root/Cargo.toml" --locked --release \
    --target x86_64-unknown-linux-musl --target-dir "$1"
