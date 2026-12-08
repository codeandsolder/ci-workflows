#!/usr/bin/env bash
# Run a portable policy with only the caller's checkout mounted. Git, API and
# other host process operations are not guest capabilities.
set -euo pipefail
[[ $# -ge 3 ]] || { echo 'usage: run.sh MODULE policy ROOT [ARG...]' >&2; exit 2; }
module=$1 policy=$2 root=$3; shift 3
here=$(cd -- "$(dirname -- "$0")" && pwd -P)
root=$(cd -- "$root" && pwd -P)
wasmer=$(bash "$here/wasmer.sh")
case "$module" in
    *.wasm) raw=$(realpath "$module") ;;
    */module.json|module.json)
        manifest=$(realpath "$module")
        expected=$(jq -er 'select(.format==2) | .wasm_sha256 | select(test("^[0-9a-f]{64}$"))' "$manifest")
        scratch=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/ci-policy.XXXXXXXX")
        trap 'rm -rf -- "$scratch"' EXIT
        raw="$scratch/ci-policy.wasm"
        gzip -dc -- "$(dirname "$manifest")/module.wasm.gz" > "$raw"
        if command -v sha256sum >/dev/null; then actual=$(sha256sum --binary < "$raw" | cut -d ' ' -f1)
        else actual=$(shasum -a 256 --binary < "$raw" | cut -d ' ' -f1); fi
        [[ $expected == "$actual" ]] || { echo 'CI policy WASM digest mismatch' >&2; exit 2; } ;;
    *) echo 'Expected compiled .wasm or policy module.json' >&2; exit 2 ;;
esac
# Mount at its canonical host pathname so absolute source paths and symlink
# targets have exactly the same identity inside the guest. The checkout is
# the sole preopen; no host environment, networking or process capabilities.
case "$(uname -s)" in
    MINGW*|MSYS*|CYGWIN*)
        # Wasmer parses the last colon as the host/guest separator. Supply
        # native Windows host paths explicitly, and preserve the POSIX guest
        # path rather than allowing MSYS to rewrite the WASI arguments.
        host_root=$(cygpath -aw "$root")
        host_module=$(cygpath -aw "$raw")
        # Upstream's Windows release uses the V8 Wasm backend exclusively.
        MSYS2_ARG_CONV_EXCL='*' "$wasmer" run --offline \
            --volume "$host_root:$root" "$host_module" -- "$policy" "$root" "$@"
        ;;
    *)
        "$wasmer" run --offline --singlepass --volume "$root:$root" "$raw" -- "$policy" "$root" "$@"
        ;;
esac
