#!/usr/bin/env bash
# Host I/O for the portable Rust compiler policy. No policy is duplicated here.
set -euo pipefail
here=$(cd -- "$(dirname -- "$0")" && pwd -P)
[[ $# -ge 2 ]] || { echo 'usage: toolchain.sh MODULE age CHANNEL | resolve TIER REQUESTED CALLER [FALLBACK]' >&2; exit 2; }
module=$(realpath "$1"); mode=$2; shift 2
guest() {
    bash "$here/run.sh" "$module" toolchain "$here"
}
load_pin() {
    if [[ -e "$1/rust-toolchain" || -L "$1/rust-toolchain" ]]; then
        echo 'use a native rust-toolchain.toml rather than rust-toolchain' >&2
        return 2
    fi
    if [[ -e "$1/rust-toolchain.toml" || -L "$1/rust-toolchain.toml" ]]; then
        jq -cn --rawfile manifest "$1/rust-toolchain.toml" '{op:"pin",$manifest}' | guest
    else
        printf 'null\n'
    fi
}
age() {
    local channel=$1 scratch status now published header
    jq -cn --arg channel "$channel" '{op:"nightly-date",$channel}' | guest >/dev/null
    scratch=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/ci-nightly.XXXXXXXX")
    (
        trap 'rm -rf -- "$scratch"' EXIT
        status=$(curl --silent --show-error --location --head --connect-timeout 10 --max-time 20 \
            --proto '=https' --proto-redir '=https' --dump-header "$scratch/headers" \
            --output /dev/null --write-out '%{http_code}' \
            "https://static.rust-lang.org/dist/${channel#nightly-}/channel-rust-nightly.toml")
        now=$(jq -cn 'now * 1000 | floor')
        case "$status" in
            403|404) published=null ;;
            2[0-9][0-9])
                # Keep the final response's header, not a proxy or redirect's.
                header=$(awk '/^HTTP\// {value=""} tolower($0) ~ /^last-modified:/ {sub(/^[^:]*:[ \t]*/, ""); sub(/\r$/, ""); value=$0} END {print value}' "$scratch/headers")
                published=$(jq -cn --arg channel "$channel" --arg header "$header" --argjson now "$now" \
                    '{op:"publication",$channel,last_modified:(if $header=="" then null else $header end),now_ms:$now}' | guest)
                ;;
            *) echo "nightly manifest lookup returned HTTP $status" >&2; exit 1 ;;
        esac
        jq -cn --arg channel "$channel" --argjson published "$published" --argjson now "$now" \
            '{op:"age",$channel,published_ms:$published,now_ms:$now}' | guest
    )
}
case "$mode" in
    age)
        [[ $# == 1 ]] || exit 2
        age "$1" | jq -er '. / 1000 | strftime("%Y-%m-%dT%H:%M:%SZ")'
        ;;
    resolve)
        [[ $# == 3 || $# == 4 ]] || exit 2
        pin=$(load_pin "$3")
        if [[ $pin == null && -n ${4:-} ]]; then pin=$(load_pin "$4"); fi
        channel=$(jq -cn --arg tier "$1" --arg requested "$2" --argjson caller "$pin" \
            '{op:"choose",$tier,$requested,$caller}' | guest | jq -er 'strings')
        if [[ $channel == nightly* ]]; then age "$channel" >/dev/null; fi
        printf '%s\n' "$channel"
        ;;
    *) echo "unknown toolchain operation: $mode" >&2; exit 2 ;;
esac
