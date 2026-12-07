#!/usr/bin/env bash
# Execute only the explicit manifest. Ordinary CI shell blocks retain their
# existing execution semantics; no implicit purity or local fallback.
set -euo pipefail
[[ $# == 2 && -n "$1" && "$2" == native && $(uname -s) == Linux ]] || {
    echo 'Declared command actions require a Linux native cache endpoint and a manifest' >&2
    exit 2
}
root=$(realpath "$(git rev-parse --show-toplevel)")
manifest=$(realpath -e -- "$1")
[[ "$manifest" == "$root/"* && -f "$manifest" ]] || {
    echo 'Native action manifest must be a regular file inside the checkout' >&2
    exit 2
}
client=${SCCACHE_BIN:-${RUSTC_WRAPPER:-}}
[[ -n "$client" ]] || { echo 'Managed sccache client required' >&2; exit 2; }
capabilities=$("$client" --capabilities)
[[ $'\n'"$capabilities"$'\n' == *$'\nnative-command-action-v1\n'* ]] || {
    echo 'Managed sccache release lacks native-command-action-v1' >&2
    exit 2
}
exec "$client" --native-action "$manifest"
