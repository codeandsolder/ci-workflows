#!/usr/bin/env bash
# Build the missing upstream platform from exactly the published source.
set -euo pipefail
[[ $# == 2 && $1 == /* && $2 =~ ^nightly-[0-9]{4}-[0-9]{2}-[0-9]{2}$ ]] || {
    echo 'usage: build-intel.sh ABSOLUTE_NEW_OUTPUT_DIR COMPILER' >&2
    exit 2
}
[[ $(uname -s) == Darwin && $(uname -m) == x86_64 ]] || {
    echo 'Use a native Intel macOS runner' >&2
    exit 2
}
[[ -n ${RUSTC_WRAPPER:-} && -n ${SCCACHE_BIN:-} ]] || {
    echo 'Canonical sccache is required to build Wasmer' >&2
    exit 2
}
out=$1 compiler=$2
[[ ! -e $out ]] || { echo 'Output directory must be new' >&2; exit 2; }
provider=$(cd -- "$(dirname -- "$0")/../.." && pwd -P)
version=7.6.0
source_sha256=7e05484c297cde4b0da2f94f97bc6dd1bfe7837dfc7f3631016bc29df57d74e6
scratch=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/wasmer-build.XXXXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
hash() { shasum -a 256 "$1" | cut -d ' ' -f1; }
curl --fail --location --silent --show-error --retry 3 --connect-timeout 15 --max-time 300 \
    --proto '=https' --proto-redir '=https' \
    --output "$scratch/source.tar.gz" "https://github.com/wasmerio/wasmer/releases/download/v$version/wasmer-full-source.tar.gz"
[[ $(hash "$scratch/source.tar.gz") == "$source_sha256" ]] || {
    echo 'Wasmer source checksum mismatch' >&2; exit 2;
}
tar -xzf "$scratch/source.tar.gz" -C "$scratch"
src="$scratch/wasmer"
[[ -s $src/Cargo.lock && -s $src/lib/cli/Cargo.toml ]]
# The exact upstream source and Cargo.lock are from the already quarantined
# release, published 2026-12-04 11:43:52 UTC. No unlocked dependency resolution.
cargo "+$compiler" fetch --locked --manifest-path "$src/lib/cli/Cargo.toml"
# The upstream compiler feature and native artifact support, without LLVM
# or V8. The reproducible build setting removes the wall-clock build date.
WASMER_REPRODUCIBLE_BUILD=1 MACOSX_DEPLOYMENT_TARGET=15.0 \
    cargo "+$compiler" build --locked --offline --release --manifest-path "$src/lib/cli/Cargo.toml" \
      --features singlepass --bin wasmer --target x86_64-apple-darwin --target-dir "$scratch/target"
binary="$scratch/target/x86_64-apple-darwin/release/wasmer"
[[ $(lipo -archs "$binary") == x86_64 ]]
[[ $("$binary" --version) == "wasmer $version" ]]
# Reject third-party dylib dependencies: the binary must run on a stock runner.
otool -L "$binary" | awk 'NR > 1 && $1 !~ "^/usr/lib/" && $1 !~ "^/System/Library/" { print; bad=1 } END { exit bad }'
# Execute the actual provider guest and its filesystem policies on this host.
gzip -dc "$provider/policy-wasm/module.wasm.gz" > "$scratch/ci-policy.wasm"
[[ $(hash "$scratch/ci-policy.wasm") == "$(jq -er .wasm_sha256 "$provider/policy-wasm/module.json")" ]]
"$binary" validate "$scratch/ci-policy.wasm"
"$binary" run --offline --singlepass --volume "$provider:$provider" "$scratch/ci-policy.wasm" -- concurrency "$provider"
"$binary" run --offline --singlepass --volume "$provider:$provider" "$scratch/ci-policy.wasm" -- sccache "$provider" '' codeandsolder/ci-workflows
printf '%s\n' '{"op":"choose","tier":"routine","requested":"","caller":"nightly-2026-12-03"}' |
    "$binary" run --offline --singlepass --volume "$provider:$provider" "$scratch/ci-policy.wasm" -- toolchain "$provider" |
    jq -e '. == "nightly-2026-12-03"'
mkdir -p "$out"
gzip -n -9 -c "$binary" > "$out/wasmer-darwin-x86_64.gz"
jq -n --arg version "$version" --arg source "$source_sha256" --arg compiler "$compiler" \
    --arg recipe "$(hash "$provider/scripts/wasmer/build-intel.sh")" --arg binary "$(hash "$binary")" \
    --arg archive "$(hash "$out/wasmer-darwin-x86_64.gz")" \
    '{version:$version,source_sha256:$source,compiler:$compiler,recipe_sha256:$recipe,binary_sha256:$binary,archive_sha256:$archive,platform:"x86_64-apple-darwin"}' \
    > "$out/manifest.json"
cat "$out/manifest.json"
