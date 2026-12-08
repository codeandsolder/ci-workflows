#!/usr/bin/env bash
set -euo pipefail
provider=$(cd -- "$(dirname -- "$0")" && pwd -P)
module=$(realpath "${1:-$provider/module.json}")
bash "$provider/wasmer.sh" >/dev/null
scratch=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/quarantine-fixture.XXXXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
repo="$scratch/repo"
mkdir -p "$repo" "$scratch/bin"
export CALLS="$scratch/calls" MODE=normal
YOUNG=$(date -u -d '1 hour ago' +%Y-%m-%dT%H:%M:%SZ)
export YOUNG
cat > "$scratch/bin/curl" <<'MOCK'
#!/usr/bin/env bash
set -euo pipefail
url=${!#}
printf '%s\n' "$url" >> "$CALLS"
case "$url" in
    https://crates.io/api/v1/crates/*)
        if [[ $MODE == offline ]]; then
            printf '\n503\n120'
            exit
        fi
        jq -cn --arg young "$YOUNG" '{versions:[{num:"1.0.0",created_at:"2020-01-01T00:00:00Z"},{num:"1.0.1",created_at:$young},{num:"1.0.2",created_at:$young},{num:"1.0.3",created_at:"2020-01-01T00:00:00Z"}]}'
        ;;
    https://api.osv.dev/v1/querybatch)
        body=$(cat)
        if [[ $MODE == broken ]]; then
            printf '%s' '{"results":[]}'
        else
            jq -c --arg mode "$MODE" '{results:[.queries[] |
              if .package.name=="affected" and (.version=="1.0.0" or (.version==null) or $mode=="vulnerable") then
                if .page_token==null then {next_page_token:"second"} else {vulns:[{id:"RUSTSEC-test"}]} end
              else {} end]}' <<< "$body"
        fi
        ;;
    https://api.osv.dev/v1/vulns/RUSTSEC-test)
        jq -cn --arg mode "$MODE" '{id:"RUSTSEC-test",affected:[{package:{name:"affected",ecosystem:"crates.io"},ranges:[{type:"SEMVER",events:[{introduced:"1.0.0"},{fixed:"1.0.1"}]}],database_specific:{informational:(if $mode=="informational" then "unmaintained" else null end)}}]} + (if $mode=="withdrawn" then {withdrawn:"2020-01-01T00:00:00Z"} else {} end)'
        ;;
    *) echo "Unexpected request: $url" >&2; exit 97 ;;
esac
printf '\n200\n'
MOCK
chmod +x "$scratch/bin/curl"
export PATH="$scratch/bin:$PATH"
cd "$repo"
git init -q -b main
git config user.name Fixture
git config user.email fixture@example.invalid
git config commit.gpgsign false
lock() {
    printf 'version = 4\n' > Cargo.lock
    while (( $# )); do
        printf '\n[[package]]\nname = "%s"\nversion = "%s"\nsource = "registry+https://github.com/rust-lang/crates.io-index"\n' "$1" "$2" >> Cargo.lock
        shift 2
    done
}
baseline() {
    git add -A
    git commit -qm baseline
}
run() {
    bash "$provider/host.sh" --module "$module" quarantine "${1:-HEAD}" "${2:-72}" "${3:-auto}"
}
expect_status() {
    local expected=$1 status=0
    shift
    "$@" > "$scratch/out" 2>&1 || status=$?
    if [[ $status != "$expected" ]]; then cat "$scratch/out" >&2; echo "Expected status $expected, got $status" >&2; exit 1; fi
}
lock affected 1.0.0 unrelated 1.0.0
baseline
: > "$CALLS"
expect_status 0 run
[[ ! -s $CALLS ]]
lock affected 1.0.3 unrelated 1.0.0
expect_status 0 run
[[ $(wc -l < "$CALLS") == 1 ]]
# Actual OSV pagination and exact package/lockfile policy.
lock affected 1.0.1 unrelated 1.0.1
: > "$CALLS"
expect_status 10 run
jq -eRs 'contains("OSV security override") and contains("unrelated 1.0.1:") and (contains("affected 1.0.1: published") | not)' "$scratch/out" >/dev/null
[[ $(jq -Rs '[split("\n")[]|select(endswith("/querybatch"))]|length' "$CALLS") == 2 ]]
for mode in broken withdrawn informational vulnerable; do
    MODE=$mode expect_status 10 run
    jq -eRs 'contains("affected 1.0.1:") and contains("unrelated 1.0.1:")' "$scratch/out" >/dev/null
done
lock affected 1.0.0 affected 1.0.1
expect_status 10 run
lock affected 9.9.9
expect_status 11 run
jq -eRs 'contains("missing authoritative")' "$scratch/out" >/dev/null
rm Cargo.lock
expect_status 1 run HEAD 72 Cargo.lock
# First tracked lockfile admits the exact published security-fix boundary,
# not arbitrary later releases; unrelated young versions remain blocked.
git add -u
printf 'new project\n' > README.md
baseline
lock affected 1.0.1 unrelated 1.0.1
git add Cargo.lock
expect_status 10 run
jq -eRs 'contains("OSV security override") and contains("unrelated 1.0.1:") and (contains("affected 1.0.1: published") | not)' "$scratch/out" >/dev/null
lock affected 1.0.2
expect_status 10 run
jq -eRs 'contains("affected 1.0.2:")' "$scratch/out" >/dev/null
echo 'Packaged quarantine: exact Git inventory, mature/young/missing releases, pagination, security exemptions and exit codes: PASS'
