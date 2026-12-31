#!/usr/bin/env bash
# Build the native test graph once and reuse its exact binaries for both
# ordinary and explicitly selected ignored tests. No profiling is enabled.
set -euo pipefail
[[ $# -ge 3 && "$2" =~ ^[0-9]+$ ]] || exit 2
ignored=$1
doc_count=$2
shift 2
((doc_count < $#)) || exit 2
doc_args=("${@:1:doc_count}")
shift "$doc_count"
cargo_args=("$@")
: "${RUSTC_WRAPPER:?mandatory managed sccache required}"
: "${CARGO_TARGET_DIR:?isolated Cargo target directory required}"
export CARGO_BUILD_WARNINGS=deny
mkdir -p "$CARGO_TARGET_DIR"
# The managed frontend may claim only a genuinely empty target. The
# inventory is local to this suite and must not prepopulate that target.
metadata=$(mktemp /tmp/.nextest-binaries.XXXXXXXX)
trap 'rm -f -- "$metadata"' EXIT
# Reuse CLI Cargo configuration (especially target runners) for execution.
configs=()
for ((i=0; i<${#cargo_args[@]}; i++)); do
    case "${cargo_args[i]}" in
        --config) configs+=(--config "${cargo_args[i+1]}"); ((i+=1)) ;;
        --config=*) configs+=("${cargo_args[i]}") ;;
    esac
done
step() {
    local start=$SECONDS rc=0
    printf 'Native test stage: %s\n' "$1" >&2
    local name=$1
    shift
    "$@" || rc=$?
    printf 'Timing: native test %s %ss (exit %s)\n' "$name" "$((SECONDS-start))" "$rc" >&2
    return "$rc"
}
step compile cargo nextest list "${cargo_args[@]}" --user-config-file none --list-type binaries-only --message-format json >"$metadata"
status=0
common=(--binaries-metadata "$metadata" --user-config-file none --ignore-default-filter --no-fail-fast --no-tests=fail "${configs[@]}")
step ordinary cargo nextest run "${common[@]}" --run-ignored default || status=1
if [[ -n "$ignored" ]]; then
    step ignored cargo nextest run "${common[@]}" --run-ignored only -E "$ignored" || status=1
fi
if ((doc_count)); then
    step doctests cargo test --doc "${doc_args[@]}" || status=1
fi
exit "$status"
