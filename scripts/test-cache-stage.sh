#!/usr/bin/env bash
# Real stage commands observe monotonic snapshots without resetting counters.
set -euo pipefail
provider=$(cd -- "$(dirname -- "$0")/.." && pwd -P)
tmp=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/cache-stage.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
cat > "$tmp/cache" <<'MOCK'
#!/usr/bin/env bash
[[ $* == '--show-stats --stats-format json' ]]
cat "$(dirname "$0")/stats.json"
MOCK
chmod +x "$tmp/cache"
export SCCACHE_BIN="$tmp/cache" CODEANDSOLDER_SCCACHE_MODE=public-actions GITHUB_STEP_SUMMARY="$tmp/summary"
snapshot() {
    jq -n --argjson n "$1" '{stats:{compile_requests:($n*3),cache_read_errors:0,cache_write_errors:0,cache_hits:{counts:{Rust:($n*2)}},cache_misses:{counts:{Rust:$n}}}}'
}
snapshot 4 > "$tmp/stats.json"
snapshot 7 > "$tmp/next.json"
bash "$provider/scripts/cache-stage.sh" compile cp "$tmp/next.json" "$tmp/stats.json" 2>"$tmp/log"
[[ $(<"$tmp/log") == *'9 requests, 6 hits, 3 misses'* ]]
[[ $(<"$tmp/summary") == *'9 requests, 6 hits, 3 misses'* ]]
status=0
bash "$provider/scripts/cache-stage.sh" failure bash -c 'exit 47' 2>"$tmp/fail" || status=$?
[[ $status == 47 ]]
snapshot 1 > "$tmp/reset.json"
bash "$provider/scripts/cache-stage.sh" reset cp "$tmp/reset.json" "$tmp/stats.json" 2>"$tmp/reset"
[[ $(<"$tmp/reset") == *'no comparable delta'* ]]
echo 'Cache stage deltas, generation changes and original exit status: PASS'
