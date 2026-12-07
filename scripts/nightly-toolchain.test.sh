#!/usr/bin/env bash
set -euo pipefail
root=$(cd -- "$(dirname -- "$0")/.." && pwd -P)
module=$(realpath "${1:-$root/policy-wasm/module.json}")
# Install the pinned runtime before replacing HTTP transport for the fixture.
bash "$root/policy-wasm/wasmer.sh" >/dev/null
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
mkdir "$scratch/caller" "$scratch/provider" "$scratch/bin"
# Exercise actual transport, including redirects and unavailable/invalid
# headers, without relying on the live distribution server or wall-clock race.
cat > "$scratch/bin/curl" <<'MOCK'
#!/usr/bin/env bash
set -euo pipefail
while [[ $# -gt 0 ]]; do
    case "$1" in
        --dump-header) header=$2; shift 2 ;;
        *) shift ;;
    esac
done
cat "$TEST_HEADERS" > "$header"
awk '/^HTTP\// {code=$2} END {print code}' "$TEST_HEADERS"
MOCK
chmod +x "$scratch/bin/curl"
export PATH="$scratch/bin:$PATH" TEST_HEADERS="$scratch/headers"
transport() { bash "$root/policy-wasm/toolchain.sh" "$module" "$@"; }
reject() { if "$@" >/dev/null 2>&1; then echo "Unexpected success: $*" >&2; exit 1; fi; }
pin() { printf '[toolchain]\nchannel = "%s"\n' "$2" > "$1/rust-toolchain.toml"; }
printf 'HTTP/1.1 302 Found\r\nLast-Modified: invalid\r\n\r\nHTTP/2 200 OK\r\nLast-Modified: Tue, 02 Jan 2024 12:00:00 GMT\r\n\r\n' > "$TEST_HEADERS"
pin "$scratch/provider" nightly-2024-01-02
[[ $(transport resolve routine '' "$scratch/caller" "$scratch/provider") == nightly-2024-01-02 ]]
pin "$scratch/caller" nightly-2024-01-01
[[ $(transport resolve routine '' "$scratch/caller" "$scratch/provider") == nightly-2024-01-01 ]]
reject transport resolve routine nightly-2024-01-02 "$scratch/caller"
pin "$scratch/caller" stable
reject transport resolve routine '' "$scratch/caller" "$scratch/provider"
[[ $(transport resolve release 1.100.0 "$scratch/caller") == 1.100.0 ]]
printf '[toolchain]\nprofile="minimal"\n' > "$scratch/caller/rust-toolchain.toml"
reject transport resolve routine '' "$scratch/caller" "$scratch/provider"
rm "$scratch/caller/rust-toolchain.toml"
touch "$scratch/caller/rust-toolchain"
reject transport resolve routine '' "$scratch/caller" "$scratch/provider"
rm "$scratch/caller/rust-toolchain"
[[ $(transport age nightly-2024-01-02) == 2024-01-02T12:00:00Z ]]
for status in 403 404 500 200; do
    printf 'HTTP/2 %s\r\n\r\n' "$status" > "$TEST_HEADERS"
    reject transport age nightly-2024-01-02
done
printf 'HTTP/2 200\r\nLast-Modified: Mon, 01 Jan 2024 12:00:00 GMT\r\n\r\n' > "$TEST_HEADERS"
reject transport age nightly-2024-01-02
reject transport age nightly-2026-02-29
echo 'Compiler pin precedence, transport, redirect header selection and fail-closed lookup passed.'
