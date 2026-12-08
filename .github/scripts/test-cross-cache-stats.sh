#!/usr/bin/env bash
set -euo pipefail
script=$(realpath .github/actions/setup-sccache/stats.sh)
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
export GITHUB_ENV="$scratch/env"
reject() {
    if "$@" >/dev/null 2>&1; then
        printf 'Unexpected success: %s\n' "$*" >&2
        exit 1
    fi
}
cross() {
    : > "$GITHUB_ENV"
    bash "$script" cross "$scratch"
}
stats() {
    jq -cn --argjson hits "$2" --argjson misses "$3" --argjson errors "${4:-0}" \
        '{stats:{cache_read_errors:$errors,cache_write_errors:0,compile_requests:($hits+$misses),cache_hits:{counts:{Rust:$hits}},cache_misses:{counts:{Rust:$misses}}}}' > "$scratch/stats.$1.json"
}
reject cross
stats empty 0 0
reject cross
stats prime 0 4
cross
[[ $(cat "$GITHUB_ENV") == CODEANDSOLDER_SCCACHE_REFRESH=true ]]
stats restore 4 0
cross
[[ $(cat "$GITHUB_ENV") == CODEANDSOLDER_SCCACHE_REFRESH=true ]]
rm "$scratch/stats.prime.json"
cross
[[ $(cat "$GITHUB_ENV") == CODEANDSOLDER_SCCACHE_REFRESH=false ]]
stats broken 1 1 1
reject cross
rm "$scratch/stats.broken.json"
[[ $(bash "$script" snapshot < "$scratch/stats.restore.json") == $'0\t0\t0\t4\t4' ]]
for bad in '{}' '{"stats":{}}' '{"stats":{"cache_read_errors":-1,"cache_write_errors":0}}' '{"stats":{"cache_read_errors":0,"cache_write_errors":"0"}}' '{"stats":{"cache_read_errors":0,"cache_write_errors":0,"cache_hits":{"counts":{"Rust":0.5}}}}'; do
    printf '%s\n' "$bad" > "$scratch/stats.bad.json"
    reject cross
    reject bash "$script" snapshot < "$scratch/stats.bad.json"
done
cp "$scratch/stats.restore.json" "$scratch/stats.bad.json"
cat "$scratch/stats.restore.json" >> "$scratch/stats.bad.json"
reject cross
reject bash "$script" snapshot < "$scratch/stats.bad.json"
echo 'Sccache snapshot, cross aggregation, refresh and malformed statistics: PASS'
