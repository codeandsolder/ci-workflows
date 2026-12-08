#!/usr/bin/env bash
# Read and aggregate statistics without introducing a runtime or daemon.
set -euo pipefail
here=$(cd -- "$(dirname -- "$0")" && pwd -P)
case "${1:-}" in
    snapshot)
        [[ $# == 1 ]] || exit 2
        jq -ser --argjson expected 1 -f "$here/stats.jq"
        ;;
    cross)
        [[ $# == 2 && -d $2 ]] || exit 2
        shopt -s nullglob
        files=("$2"/stats.?*.json)
        (( ${#files[@]} > 0 )) || { echo 'No in-container sccache statistics; cross build did not use the canonical cache' >&2; exit 1; }
        totals=$(jq -ser --argjson expected "${#files[@]}" -f "$here/stats.jq" -- "${files[@]}")
        read -r read_errors write_errors misses hits requests <<< "$totals"
        (( read_errors == 0 && write_errors == 0 )) || { echo "In-container sccache backend errors: read=$read_errors write=$write_errors" >&2; exit 1; }
        (( requests > 0 && (hits > 0 || misses > 0) )) || { echo 'No cacheable compiler requests observed inside cross containers' >&2; exit 1; }
        printf 'cross compiler-cache totals: %s requests, %s hits, %s misses\n' "$requests" "$hits" "$misses"
        printf 'CODEANDSOLDER_SCCACHE_REFRESH=%s\n' "$([[ $misses -gt 0 ]] && echo true || echo false)" >> "${GITHUB_ENV:?}"
        ;;
    *) echo 'usage: stats.sh snapshot | cross DIRECTORY' >&2; exit 2 ;;
esac
