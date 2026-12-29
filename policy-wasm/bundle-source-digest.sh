#!/usr/bin/env bash
# Hash the exact source inventory from the policy package's working directory.
policy_source_digest() (
    set -euo pipefail
    case "$1" in
        guest)
            [[ -z $(find src -path src/host -prune -o ! -type d ! -type f -print -quit) ]] || exit 1
            { printf '%s\0' Cargo.toml Cargo.lock build.sh; find src -path src/host -prune -o -type f -print0; }
            ;;
        native)
            [[ -z $(find src/host ! -type d ! -type f -print -quit) ]] || exit 1
            { printf '%s\0' Cargo.toml Cargo.lock build-host.sh src/suite_types.rs src/impact_types.rs src/calendar.rs src/lib.rs; find src/host -type f -print0; }
            ;;
        *) exit 2 ;;
    esac | LC_ALL=C sort -z | xargs -0 sha256sum -- | sha256sum | cut -d ' ' -f 1
)
