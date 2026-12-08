#!/usr/bin/env bash
# Real native host + WASI decisions, with only GitHub HTTP transport mocked.
set -euo pipefail
provider=$(cd -- "$(dirname -- "$0")/.." && pwd -P)
module=$(realpath "${1:-$provider/policy-wasm/module.json}")
scratch=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/fleet-transport.XXXXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
mkdir -p "$scratch/bin"
export CALLS="$scratch/calls" STATE="$scratch/state" VARIANT=single
OLD_DATE=$(date -u -d '4 days ago' +%Y-%m-%dT%H:%M:%SZ)
export OLD_DATE
export HEAD_SHA=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa PR_SHA=bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb
cat > "$scratch/bin/gh" <<'MOCK'
#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "$*" >> "$CALLS"
endpoint=${!#}
method=GET
while (( $# )); do
    case "$1" in
        -X) method=$2; shift ;;
    esac
    shift
done
case "$endpoint" in
    repos/demo/repo/pulls\?*) printf '%s\n' '[{"number":1,"state":"open","user":{"login":"renovate[bot]"},"head":{"sha":"abc"}}]' ;;
    repos/demo/repo/pulls/1)
        if [[ $VARIANT == stale ]]; then sha=changed; else sha=abc; fi
        jq -cn --arg sha "$sha" '{state:"open",user:{login:"renovate[bot]"},head:{sha:$sha}}'
        ;;
    repos/demo/repo/commits/abc/check-runs\?*)
        ids='[123]'
        if [[ $VARIANT != single && $VARIANT != stale ]]; then ids='[123,124]'; fi
        jq -cn --argjson ids "$ids" '{check_runs:[$ids[] | {id:.,app:{slug:"github-actions"},status:"completed",conclusion:"failure"}]}'
        ;;
    repos/demo/repo/actions/jobs/123|repos/demo/repo/actions/jobs/124)
        id=${endpoint##*/}
        label='Quarantine newly introduced crates.io versions'
        if [[ $id == 124 && $VARIANT == mixed ]]; then label=Clippy; fi
        jq -cn --argjson id "$id" --arg label "$label" '{id:$id,run_id:444,status:"completed",conclusion:"failure",head_sha:"abc",run_attempt:1,steps:[{name:$label,conclusion:"failure"}]}'
        ;;
    repos/demo/repo/actions/jobs/*/logs)
        date=$OLD_DATE
        if [[ $VARIANT == young && $endpoint == */124/logs ]]; then date=$(date -u +%Y-%m-%dT%H:%M:%SZ); fi
        printf 'Cargo release-age quarantine is still active:\n- abc 1.0.0: published %s, younger than 72h\n' "$date"
        ;;
    repos/demo/repo/actions/runs/444/jobs\?*)
        ids='[123,124]'
        if [[ $VARIANT == extra ]]; then ids='[123,124,999]'; fi
        jq -cn --argjson ids "$ids" '{jobs:[$ids[]|{id:.,status:"completed",conclusion:"failure"}]}'
        ;;
    repos/demo/repo/actions/jobs/123/rerun|repos/demo/repo/actions/runs/444/rerun-failed-jobs)
        [[ $method == POST ]] ;;
    repos/codeandsolder/example/actions/runs\?*)
        case "$endpoint" in
            *status=queued\&*|*status=in_progress\&*) printf '%s\n' '{"workflow_runs":[{"id":42,"head_branch":"main"}]}' ;;
            *) printf '%s\n' '{"workflow_runs":[]}' ;;
        esac ;;
    repos/codeandsolder/example/actions/runs/42/jobs\?*)
        if [[ $VARIANT == hosted ]]; then
            printf '%s\n' '{"jobs":[{"id":1,"status":"queued","labels":["ubuntu-latest"]},{"id":2,"status":"queued","labels":["macos-15-intel"]},{"id":3,"status":"queued","labels":[]},{"id":4,"status":"in_progress","labels":["self-hosted"]}]}'
        else
            printf '%s\n' '{"jobs":[{"id":1,"status":"queued","labels":["self-hosted","missing"]},{"id":2,"status":"queued","labels":["ubuntu-26.04"]},{"id":3,"status":"queued","labels":[]},{"id":4,"status":"in_progress","labels":["self-hosted"]},{"id":5,"status":"queued","labels":["Linux","X64"]}]}'
        fi ;;
    repos/codeandsolder/example/actions/runners\?*)
        [[ $VARIANT != hosted ]]
        if [[ $endpoint == *page=1 ]]; then
            # 100 unrelated runners force a second page; the matching runner
            # lives only on page two.
            jq -cn '{runners:[range(100)|{name:("other-"+tostring),status:"online",busy:false,labels:[{name:"other"}]}]}'
        else
            printf '%s\n' '{"runners":[{"name":"acer","status":"online","busy":true,"labels":[{"name":"self-hosted"},{"name":"Linux"},{"name":"X64"}]}]}'
        fi ;;
    installation/repositories\?*)
        printf '%s\n' '{"repositories":[{"full_name":"codeandsolder/example","archived":false},{"full_name":"codeandsolder/Hayro","archived":false},{"full_name":"codeandsolder/anubis","archived":false},{"full_name":"codeandsolder/archived","archived":true},{"full_name":"someone/other","archived":false}]}' ;;
    repos/codeandsolder/test)
        if [[ $method == PATCH ]]; then
            jq -e '.allow_auto_merge == true' >/dev/null
            touch "$STATE/enabled"
        fi
        enabled=false
        if [[ -f $STATE/enabled ]]; then enabled=true; fi
        jq -cn --argjson enabled "$enabled" '{full_name:"codeandsolder/test",archived:false,disabled:false,default_branch:"main",allow_auto_merge:$enabled}'
        ;;
    repos/codeandsolder/test/rules/branches/main)
        [[ $VARIANT != no-rules ]]
        if [[ -f $STATE/rules && $VARIANT != inactive ]]; then
            jq '[.rules[]+{ruleset_id:10}]' "$STATE/rules"
        else printf '%s\n' '[]'; fi ;;
    repos/codeandsolder/test/pulls/1)
        jq -cn --arg sha "$PR_SHA" '{merged:true,base:{ref:"main",repo:{full_name:"codeandsolder/test"}},head:{sha:$sha}}' ;;
    repos/codeandsolder/test/git/ref/heads/main)
        jq -cn --arg sha "$HEAD_SHA" '{object:{sha:$sha}}' ;;
    repos/codeandsolder/test/commits/*/check-runs\?*)
        sha=${endpoint#*/commits/}; sha=${sha%%/*}
        conclusion=success
        if [[ $VARIANT == bad-proof && $sha == "$PR_SHA" ]]; then conclusion=skipped; fi
        jq -cn --arg sha "$sha" --arg conclusion "$conclusion" '{check_runs:[{name:"CI merge gate / Verify expected job results",head_sha:$sha,app:{slug:"github-actions",id:15368},status:"completed",conclusion:$conclusion}]}'
        ;;
    repos/codeandsolder/test/rulesets\?*)
        if [[ -f $STATE/rules ]]; then printf '%s\n' '[{"name":"Native Renovate CI","id":10}]'; else printf '%s\n' '[]'; fi ;;
    repos/codeandsolder/test/rulesets)
        [[ $method == POST ]]
        jq '.+{id:10}' > "$STATE/rules"
        cat "$STATE/rules" ;;
    repos/codeandsolder/test/rulesets/10) cat "$STATE/rules" ;;
    *) echo "Unexpected API request: $endpoint" >&2; exit 42 ;;
esac
MOCK
chmod +x "$scratch/bin/gh"
export PATH="$scratch/bin:$PATH"
mkdir -p "$STATE"
run() { bash "$provider/policy-wasm/host.sh" --module "$module" "$@"; }
expect() {
    local expected=$1 status=0
    shift
    "$@" > "$scratch/out" 2> "$scratch/error" || status=$?
    if [[ $status != "$expected" ]]; then cat "$scratch/out" "$scratch/error" >&2; echo "Expected $expected, got $status" >&2; exit 1; fi
}
mutations() { jq -Rs '[split("\n")[]|select(test(" -X (POST|PATCH) "))]|length' "$CALLS"; }
# GitHub runner pagination, resolved selectors and hosted-only API avoidance.
: > "$CALLS"
VARIANT=hosted expect 0 run runner-availability audit
jq -e '.results|length==1 and .[0].workflowRuns==1 and .[0].waiting[0].availability.status=="not-self-hosted"' "$scratch/out"
jq -eRs 'contains("/actions/runners?")|not' "$CALLS"
VARIANT=custom expect 1 run runner-availability audit codeandsolder/example
jq -e '[.results[0].waiting[].availability.status]==["unregistered","not-self-hosted","unresolved","busy"]' "$scratch/out"
jq -eRs 'contains("page=2")' "$CALLS"
VARIANT=custom expect 0 run runner-availability require codeandsolder/example SELF-HOSTED linux X64
jq -e '.status=="busy" and .matching==["acer"]' "$scratch/out"
expect 1 run runner-availability require codeandsolder/hayro self-hosted
# Expired age holds: exact check set, no mutations by default.
: > "$CALLS"
expect 0 run renovate-recheck --repo=demo/repo
jq -es 'any(.[];.type=="dry-run" and .jobId==123)' "$scratch/out"
[[ $(mutations) == 0 ]]
expect 0 run renovate-recheck --repo=demo/repo --apply
jq -es 'any(.[];.type=="rerun" and .jobId==123)' "$scratch/out"
[[ $(mutations) == 1 ]]
for variant in mixed young stale extra; do
    : > "$CALLS"
    VARIANT=$variant expect 0 run renovate-recheck --repo=demo/repo --apply
    [[ $(mutations) == 0 ]]
done
: > "$CALLS"
VARIANT=all-aged expect 0 run renovate-recheck --repo=demo/repo --apply
jq -es 'any(.[];.type=="rerun" and .jobIds==[123,124])' "$scratch/out"
[[ $(mutations) == 1 ]]
jq -eRs 'contains("/actions/runs/444/rerun-failed-jobs")' "$CALLS"
# Native enrollment is explicitly requested, evidence-backed and idempotent.
context='CI merge gate / Verify expected job results'
: > "$CALLS"
expect 0 run native-automerge plan codeandsolder/test 1 "$context"
jq -e '.apply==false and .desired.rules[0].parameters.required_status_checks==[{"context":"CI merge gate / Verify expected job results","integration_id":15368}]' "$scratch/out"
[[ $(mutations) == 0 ]]
for variant in no-rules bad-proof inactive; do
    rm -f "$STATE/rules" "$STATE/enabled"
    : > "$CALLS"
    VARIANT=$variant expect 1 run native-automerge apply codeandsolder/test 1 "$context"
    [[ ! -e $STATE/enabled ]]
    jq -eRs 'contains(" -X PATCH ")|not' "$CALLS"
done
rm -f "$STATE/rules" "$STATE/enabled"
: > "$CALLS"
expect 0 run native-automerge apply codeandsolder/test 1 "$context"
[[ $(mutations) == 2 && -f $STATE/enabled ]]
jq -e '.bypass_actors==[] and .rules[0].parameters.strict_required_status_checks_policy==true' "$STATE/rules"
: > "$CALLS"
expect 0 run native-automerge apply codeandsolder/test 1 "$context"
[[ $(mutations) == 0 ]]
jq '.bypass_actors=[{"actor_id":1}]' "$STATE/rules" > "$STATE/changed"
mv "$STATE/changed" "$STATE/rules"
: > "$CALLS"
expect 1 run native-automerge apply codeandsolder/test 1 "$context"
[[ $(mutations) == 0 ]]
printf 'Native fleet transport: runner admission, exact reruns, explicit enrollment: PASS\n'
