#!/usr/bin/env bash
# Resolve the CI policy without mutating Cargo config files or the compiler.
# stdout is a single environment assignment (or empty for Cargo-native defaults).
set -euo pipefail
[[ $# == 2 ]] || { echo 'usage: resolve.sh POLICY COMPILER_HOST' >&2; exit 2; }
policy=$1
host=$2
[[ $host =~ ^[a-zA-Z0-9_][a-zA-Z0-9_.-]*$ ]] || { echo 'invalid compiler host' >&2; exit 2; }
[[ $policy != *$'\n'* && $policy != *$'\r'* ]] || { echo 'multiline Rust flags are unsupported' >&2; exit 2; }
# An explicitly encoded global value wins even over explicit RUSTFLAGS.
if [[ -v CARGO_ENCODED_RUSTFLAGS ]]; then
    echo 'ambient CARGO_ENCODED_RUSTFLAGS conflicts with the CI Rust flags policy' >&2
    exit 2
fi
case "$policy" in
    auto|cargo)
        if [[ -v RUSTFLAGS ]]; then
            echo 'ambient RUSTFLAGS would override target-specific Cargo flags' >&2
            exit 2
        fi
        if [[ $policy == auto && $host == x86_64-* ]]; then
            # Scope the default to the actual compiler host, not the runner
            # architecture. Foreign targets retain their Cargo configuration.
            name="CARGO_TARGET_$(printf '%s' "$host" | tr '[:lower:].-' '[:upper:]__')_RUSTFLAGS"
            [[ $name =~ ^[A-Z0-9_]+$ ]] || exit 2
            value=${!name-'-C target-cpu=x86-64-v2'}
            [[ $value != *$'\n'* && $value != *$'\r'* ]] || exit 2
            printf '%s=%s\n' "$name" "$value"
        fi
        ;;
    *)
        # Explicit global flags (including an empty string) are intentional.
        printf 'RUSTFLAGS=%s\n' "$policy"
        ;;
esac
