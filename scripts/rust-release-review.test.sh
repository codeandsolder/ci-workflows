#!/usr/bin/env bash
set -euo pipefail
root=$(cd -- "$(dirname -- "$0")/.." && pwd -P)
module=$(realpath "${1:-$root/policy-wasm/module.json}")
# Preinstall the pinned runtime before replacing HTTP and GitHub transport.
bash "$root/policy-wasm/wasmer.sh" >/dev/null
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
mkdir "$scratch/bin"
export TEST_MANIFEST="$scratch/manifest" TEST_ISSUES="$scratch/issues" TEST_CALLS="$scratch/calls" TEST_BODY="$scratch/body"
cat > "$scratch/bin/curl" <<'MOCK'
#!/usr/bin/env bash
set -euo pipefail
[[ ${!#} == https://static.rust-lang.org/dist/channel-rust-stable.toml ]]
[[ ${FAIL_HTTP:-} != 1 ]]
cat "$TEST_MANIFEST"
MOCK
cat > "$scratch/bin/gh" <<'MOCK'
#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "$1" >> "$TEST_CALLS"
case "$1" in
    label)
        [[ $2 == create && $3 == automation:rust-release ]]
        ;;
    api)
        [[ " $* " == *' --paginate --slurp repos/owner/repo/issues '* && " $* " == *' state=all '* ]]
        [[ ${FAIL_INVENTORY:-} != 1 ]]
        cat "$TEST_ISSUES"
        ;;
    issue)
        [[ $2 == create && " $* " == *' --label automation:rust-release '* ]]
        printf '%s\n' "${!#}" > "$TEST_BODY"
        printf 'https://github.com/owner/repo/issues/1\n'
        ;;
    *) exit 99 ;;
esac
MOCK
chmod +x "$scratch/bin/"*
export PATH="$scratch/bin:$PATH"
cat > "$TEST_MANIFEST" <<'MANIFEST'
manifest-version = "2"
date = "2026-11-12"
[pkg.cargo]
version = "0.101.0"
[pkg.rust]
version = "1.100.0 (abcdef 2026-11-10)"
[pkg.rust.target.x86_64-unknown-linux-gnu]
version = "9.9.9"
MANIFEST
cp "$TEST_MANIFEST" "$scratch/good"
review() { bash "$root/policy-wasm/host.sh" --module "$module" stable-release-review "${1:-owner/repo}"; }
reject() { if "$@" >/dev/null 2>&1; then echo "Unexpected success: $*" >&2; exit 1; fi; }
printf '%s\n' '[[{"number":1,"body":null},{"number":2,"body":"<!-- rust-stable-1.100.0 -->","pull_request":{}},{"number":3,"body":"<!-- rust-stable-1.100.01 -->"}],[{"number":4,"body":"<!-- rust-stable-1.100.0 -->"}]]' > "$TEST_ISSUES"
: > "$TEST_CALLS"
[[ $(review) == '{"existing":4}' ]]
[[ $(cat "$TEST_CALLS") == $'label\napi' ]]
# CRLF channel manifest retains the same release identity.
sed 's/$/\r/' "$scratch/good" > "$TEST_MANIFEST"
[[ $(review) == '{"existing":4}' ]]
printf '%s\n' '[[]]' > "$TEST_ISSUES"
: > "$TEST_CALLS"
[[ $(review) == '{"created":"https://github.com/owner/repo/issues/1"}' ]]
[[ $(cat "$TEST_CALLS") == $'label\napi\nissue' ]]
[[ $(cat "$TEST_BODY") == *'<!-- rust-stable-1.100.0 -->'* && $(cat "$TEST_BODY") == *'<!-- automation-queue:rust-release -->'* && $(cat "$TEST_BODY") == *'quarantined nightly'* ]]
: > "$TEST_CALLS"
FAIL_HTTP=1 reject review
reject review invalid-repository
for invalid in '2026-02-31' 'nightly'; do
    case "$invalid" in
        nightly) sed 's/1\.100\.0/nightly/' "$scratch/good" ;;
        *) sed "s/2026-11-12/$invalid/" "$scratch/good" ;;
    esac > "$TEST_MANIFEST"
    reject review
done
[[ ! -s "$TEST_CALLS" ]]
cp "$scratch/good" "$TEST_MANIFEST"
FAIL_INVENTORY=1 reject review
[[ $(cat "$TEST_CALLS") == $'label\napi' ]]
echo 'Stable review: exact release, CRLF, paginated deduplication, issue creation and failure behavior: PASS'
