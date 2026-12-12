#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "$0")"
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
compiler=$(jq -er .compiler module.json)
other=nightly-2026-11-26
[[ $compiler != "$other" ]] || other=nightly-2026-12-03
gzip -dc module.wasm.gz > "$scratch/bundle.wasm"
cp "$scratch/bundle.wasm" "$scratch/distinct.wasm"
printf '\x00\x01\x00' >> "$scratch/distinct.wasm"
printf 'not wasm' > "$scratch/invalid.wasm"
verify() {
    local file=$1 version=$2 expected=$3
    : > "$scratch/output"
    if GITHUB_OUTPUT="$scratch/output" bash package.sh verify "$scratch/$file.wasm" "$version"; then
        [[ $expected != fail && $(cat "$scratch/output") == "identical=$expected" ]]
    else
        [[ $expected == fail && ! -s "$scratch/output" ]]
    fi
}
verify bundle "$compiler" true
verify bundle "$other" true
verify distinct "$other" false
verify distinct "$compiler" fail
verify invalid "$other" fail
# Host-only sources do not participate in the WASI target. A transport
# change must not force a guest artifact rebuild, but guest edits still do.
if [[ -d src/host ]]; then
    mkdir "$scratch/source"
    cp -a Cargo.toml Cargo.lock build.sh package.sh bundle-source-digest.sh wasmer.sh module.json module.wasm.gz src "$scratch/source/"
    printf '// host-only edit\n' >> "$scratch/source/src/host/main.rs"
    (cd "$scratch/source"; bash package.sh verify "$scratch/bundle.wasm" "$compiler")
    printf '// guest edit\n' >> "$scratch/source/src/main.rs"
    if (cd "$scratch/source"; bash package.sh verify "$scratch/bundle.wasm" "$compiler"); then
        echo 'Guest source changes must invalidate the bundled policy' >&2
        exit 1
    fi
fi
