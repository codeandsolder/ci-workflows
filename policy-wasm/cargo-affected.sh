#!/usr/bin/env bash
# Native Cargo/Git transport. Selection and argv expansion remain in WASI.
set -euo pipefail
here=$(cd -- "$(dirname -- "$0")" && pwd -P)
[[ $# -ge 3 ]] || { echo 'usage: cargo-affected.sh MODE MODULE ROOT ARGS...' >&2; exit 2; }
mode=$1 module=$(realpath "$2") root=$(cd -- "$3" && pwd -P)
shift 3
cd -- "$root"
scratch=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/ci-affected.XXXXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
guest() {
    bash "$here/run.sh" "$module" "$1" "$root"
}
case "$mode" in
    plan)
        [[ $# == 5 && -n $5 ]] || exit 2
        config=$1 event=$2 base=$3 head=$4 output=$5
        [[ -n $config && $config != /* && -f $config && ! -L $config &&
            $(realpath -- "$config") == "$root/$config" ]] || {
            echo 'policy config must be an ordinary checkout-relative file' >&2; exit 2;
        }
        cargo metadata --format-version 1 --no-deps > "$scratch/metadata.json"
        : > "$scratch/changed"
        if [[ $event == pull_request ]]; then
            [[ $base =~ ^[0-9a-f]{40}$ && $head =~ ^[0-9a-f]{40}$ ]] &&
                [[ $(git cat-file -t "$base") == commit && $(git cat-file -t "$head") == commit ]] || {
                echo 'PR requires exact base and head commit hashes' >&2; exit 2;
            }
            git diff --no-renames --name-only -z --diff-filter=ACMRTD "$base...$head" -- > "$scratch/paths"
            # Git path bytes must round trip unchanged; do not silently
            # replace malformed UTF-8 and thereby select a different path.
            iconv -f UTF-8 -t UTF-8 "$scratch/paths" > "$scratch/changed"
        fi
        jq -cn --arg event "$event" --rawfile paths "$scratch/changed" \
            --slurpfile metadata "$scratch/metadata.json" --slurpfile policy "$config" \
            '{$event,changed:($paths|split("\u0000")|map(select(length>0))),metadata:$metadata[0],policy:$policy[0]}' \
            | guest cargo-affected-plan > "$scratch/plan.json"
        jq -er '
            . as $plan |
            ["affected_packages","has_code","run_full","extra_flags","test_matrix"][] as $key |
            if ($plan|has($key)) then "\($key)=\($plan[$key]|tojson)" else error("Missing output "+$key) end
        ' "$scratch/plan.json" >> "$output"
        jq -r '"Cargo CI scope: "+(if .run_full then "full" else "affected" end)+"; "+.reason,
            "Packages ("+(.affected_packages|length|tostring)+"): "+(.affected_packages|join(", "))' "$scratch/plan.json"
        ;;
    run)
        [[ $# == 2 ]] || exit 2
        jq -cn --argjson packages "$1" --argjson command "$2" '{$packages,$command}' \
            | guest cargo-affected-args > "$scratch/args.json"
        # NUL delimiters preserve whitespace, quotes, empty args and newlines.
        # OS argv cannot represent NUL within an argument.
        jq -je 'if type=="array" and length>=3 and .[0]=="cargo" and
            all(.[]; type=="string" and (contains("\u0000")|not)) then
            .[] | ., "\u0000" else error("Invalid Cargo argv") end' "$scratch/args.json" > "$scratch/args"
        argv=()
        while IFS= read -r -d '' argument; do argv+=("$argument"); done < "$scratch/args"
        printf 'Running:'
        printf ' %q' "${argv[@]}"
        printf '\n'
        "${argv[@]}"
        ;;
    *) echo "Unknown Cargo affected operation: $mode" >&2; exit 2 ;;
esac
