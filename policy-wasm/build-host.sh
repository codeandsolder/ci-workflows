#!/usr/bin/env bash
set -euo pipefail
[[ $# == 1 && $1 == /* ]] || { echo 'usage: build-host.sh ABSOLUTE_TARGET_DIR' >&2; exit 2; }
here=$(cd -- "$(dirname -- "$0")" && pwd -P)
exec cargo --config 'build.rustflags=["-Zlocation-detail=none","-Cstrip=symbols","-Clinker=rust-lld"]' build --manifest-path "$here/Cargo.toml" --locked --release --features host --bin ci-host --target x86_64-unknown-linux-musl --target-dir "$1"
