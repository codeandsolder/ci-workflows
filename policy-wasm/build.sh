#!/usr/bin/env bash
# Build reproducibly with the managed compiler/cache and canonical locations.
set -euo pipefail
[[ $# == 1 && $1 == /* ]] || { echo 'usage: build.sh ABSOLUTE_TARGET_DIR' >&2; exit 2; }
here=$(cd -- "$(dirname -- "$0")" && pwd -P)
exec cargo --config 'build.rustflags=["-Zlocation-detail=none"]' build \
    --manifest-path "$here/Cargo.toml" --locked --release --target wasm32-wasip1 --target-dir "$1"
