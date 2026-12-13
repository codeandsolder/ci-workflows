#!/usr/bin/env bash
# Observe one validation stage without resetting or replacing the compiler cache.
set -euo pipefail
[[ $# -ge 2 && $1 =~ ^[a-zA-Z0-9][a-zA-Z0-9_.-]*$ ]] || { echo 'usage: cache-stage.sh LABEL COMMAND...' >&2; exit 2; }
label=$1
shift
here=$(cd -- "$(dirname -- "$0")/.." && pwd -P)
snapshot() {
    [[ -n ${SCCACHE_BIN:-} && -n ${CODEANDSOLDER_SCCACHE_MODE:-} ]] || return 1
    "$SCCACHE_BIN" --show-stats --stats-format json | bash "$here/.github/actions/setup-sccache/stats.sh" snapshot
}
before=$(snapshot) || before=''
start=$SECONDS
rc=0
"$@" || rc=$?
elapsed=$((SECONDS-start))
after=$(snapshot) || after=''
if [[ -n $before && -n $after ]]; then
    read -r br bw bm bh bq <<< "$before"
    read -r ar aw am ah aq <<< "$after"
    if ((ar >= br && aw >= bw && am >= bm && ah >= bh && aq >= bq)); then
        scope=runner-local
        if [[ $CODEANDSOLDER_SCCACHE_MODE != public-actions ]]; then scope=shared-daemon; fi
        printf 'Cache stage %s (%s): %ss, %s requests, %s hits, %s misses, %s read errors, %s write errors\n' \
            "$label" "$scope" "$elapsed" "$((aq-bq))" "$((ah-bh))" "$((am-bm))" "$((ar-br))" "$((aw-bw))" >&2
        if [[ -n ${GITHUB_STEP_SUMMARY:-} ]]; then
            printf -- '- Cache stage %s (%s): %ss; %s requests, %s hits, %s misses\n' \
                "$label" "$scope" "$elapsed" "$((aq-bq))" "$((ah-bh))" "$((am-bm))" >> "$GITHUB_STEP_SUMMARY"
        fi
    else
        printf 'Cache stage %s: daemon counters changed generation; no comparable delta\n' "$label" >&2
    fi
else
    printf 'Cache stage %s: %ss (statistics unavailable)\n' "$label" "$elapsed" >&2
fi
exit "$rc"
