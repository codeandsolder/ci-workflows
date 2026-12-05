#!/usr/bin/env bash
# Verify scheduling, resource admission and failure behavior independently of
# compiler/cache availability. The provider integration fixture tests real jobs.
set -euo pipefail
here=$(cd -- "$(dirname -- "$0")" && pwd)
# shellcheck source=scripts/local-ci-schedule.sh
source "$here/local-ci-schedule.sh"
if [[ $# == 2 ]]; then
    root=$2
    mode=$1
else
    root=$(mktemp -d)
    trap 'rm -rf -- "$root"' EXIT
    cat >"$root/plan.json" <<'JSON'
{"jobs":[
 {"id":"strict-root","kind":"strict-rust","needs":[]},
 {"id":"strict-fuzz","kind":"strict-rust","needs":[]},
 {"id":"native-one","kind":"rust-sccache","needs":[]},
 {"id":"native-two","kind":"rust-sccache","needs":[]},
 {"id":"policy","kind":"quarantine","needs":[]},
 {"id":"after","kind":"clone-regression","needs":["native-two","strict-root","policy"]}
]}
JSON
    mkdir "$root/pass" "$root/fail" "$root/fast"
    bash "$0" pass "$root/pass" >"$root/pass.log" 2>&1 || { cat "$root/pass.log"; exit 1; }
    test "$(wc -l <"$root/pass/finished")" -eq 6
    test -f "$root/pass/overlap"
    test -f "$root/pass/policy-overlap"
    if bash "$0" fail "$root/fail" >"$root/fail.log" 2>&1; then
        echo 'failed plan was accepted' >&2
        exit 1
    fi
    test ! -f "$root/fail/done-after"
    test "$(find "$root/fail" -name 'active-*' | wc -l)" -eq 0
    bash "$0" fast "$root/fast" >"$root/fast.log" 2>&1 || { cat "$root/fast.log"; exit 1; }
    test "$(wc -l <"$root/fast/finished")" -eq 6
    echo 'Local CI scheduler: dependency, compiler budget, native-target exclusivity, concurrent policy work, failure and short-lived jobs passed'
    exit
fi
local_ci_run_job() {
    local entry=$1 dir=$2 weight=$3 id kind total=0 native=0 count=0 item
    id=$(jq -er .id <<<"$entry")
    kind=$(jq -er .kind <<<"$entry")
    while IFS= read -r dep; do
        test -f "$root/done-$dep"
    done < <(jq -r '.needs[]' <<<"$entry")
    (
        flock -x 9
        if [[ "$kind" == rust-sccache || "$kind" == strict-rust ]]; then
            printf '%s %s\n' "$kind" "$weight" >"$root/active-$id"
            for item in "$root"/active-*; do
                read -r item_kind item_weight <"$item"
                ((total+=item_weight))
                ((count+=1))
                if [[ "$item_kind" == rust-sccache ]]; then ((native+=1)); fi
            done
            ((total <= 8 && native <= 1 && count <= 2))
            if ((count == 2)); then touch "$root/overlap"; fi
        elif [[ "$kind" == quarantine ]]; then
            if compgen -G "$root/active-*" >/dev/null; then touch "$root/policy-overlap"; fi
        fi
    ) 9>"$root/resource.lock"
    if [[ "$mode" == pass ]]; then
        # A barrier, not timing luck: the initial strict pair cannot
        # finish before the policy job and both compiler lanes overlap.
        if [[ "$id" == strict-root || "$id" == strict-fuzz ]]; then
            for ((i=0; i<200; i++)); do
                if [[ -f "$root/overlap" && -f "$root/policy-overlap" ]]; then break; fi
                sleep .025
            done
            test -f "$root/overlap"
            test -f "$root/policy-overlap"
        elif [[ "$kind" == quarantine ]]; then
            for ((i=0; i<200; i++)); do
                if compgen -G "$root/active-*" >/dev/null; then touch "$root/policy-overlap"; break; fi
                sleep .025
            done
            test -f "$root/policy-overlap"
        fi
    elif [[ "$mode" == fail ]]; then sleep .25; fi
    (
        flock -x 9
        rm -f -- "$root/active-$id"
    ) 9>"$root/resource.lock"
    if [[ "$mode" == fail && "$id" == strict-root ]]; then return 42; fi
    touch "$root/done-$id"
    printf '%s\n' "$dir" >/dev/null
}
local_ci_finish_job() {
    local entry=$1 dir=$2 status=$3
    printf '%s %s\n' "$(jq -er .id <<<"$entry")" "$status" >>"$root/finished"
    test -d "$dir"
    return "$status"
}
schedule_local_ci_jobs "$(dirname "$root")/plan.json" "$root" 8 false
