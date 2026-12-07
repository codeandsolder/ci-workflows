#!/usr/bin/env bash
set -euo pipefail
[[ $# == 2 && -n $1 && -n $2 ]] || { echo 'usage: detect-cargo.sh CHECKOUT OUTPUT' >&2; exit 2; }
# Only the tracked candidate defines its language; untracked scratch is irrelevant.
count=$(git -C "$1" ls-files -z -- Cargo.toml ':(glob)**/Cargo.toml' | tr -cd '\000' | wc -c)
rust=false
if (( count > 0 )); then rust=true; fi
printf 'rust=%s\n' "$rust" >> "$2"
printf 'Tracked Cargo manifests: %d; Rust gate: %s\n' "$count" "$rust"
