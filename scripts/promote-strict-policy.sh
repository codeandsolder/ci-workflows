#!/usr/bin/env bash
# Verify or prepare coherent both immutable strict-policy pin updates.
set -euo pipefail
root=$(cd -- "$(dirname -- "$0")/.." && pwd -P)
rust="$root/.github/workflows/rust-sccache.yml"
python="$root/.github/workflows/source-quality.yml"

# Capture exactly one published pin in each of the two workflow contracts.
rust_pins() {
    sed -nE '/^[[:space:]]*repository: codeandsolder\/rust-skills2$/ { n; s/^[[:space:]]*ref: ([a-f0-9]{40}) # ci-policy$/\1/p; }' "$rust"
}
python_pins() {
    sed -nE 's|^[[:space:]]*uses: codeandsolder/rust-skills2/\.github/actions/python-strict@([a-f0-9]{40}) # ci-policy$|\1|p' "$python"
}
verify() {
    local a b
    a=$(rust_pins)
    b=$(python_pins)
    if [[ ! "$a" =~ ^[a-f0-9]{40}$ || "$a" != "$b" ]]; then
        printf 'Expected exactly one matching immutable Rust and Python strict policy pin.\n' >&2
        return 1
    fi
    printf '%s\n' "$a"
}

case $# in
    0) verify ;;
    2)
        old=$(verify)
        mirror=$1 revision=$2
        [[ "$revision" =~ ^[a-f0-9]{40}$ ]] || { echo "Expected full immutable strict policy SHA" >&2; exit 2; }
        git -C "$mirror" merge-base --is-ancestor "$revision" origin/ci-policy
        for file in scripts/strict_clippy.sh .github/actions/python-strict/action.yml policy-wasm/module.json; do
            git -C "$mirror" cat-file -e "$revision:$file"
        done
        # Both selectors are known unique and valid before touching either.
        sed -i -E "/^[[:space:]]*repository: codeandsolder\/rust-skills2$/ { n; s/(ref: )$old( # ci-policy)$/\1$revision\2/; }" "$rust"
        sed -i -E "s|(uses: codeandsolder/rust-skills2/\.github/actions/python-strict@)$old( # ci-policy)$|\1$revision\2|" "$python"
        verify
        ;;
    *) echo "Usage: $0 [RUST_SKILLS2_MIRROR MERGED_SHA]" >&2; exit 2 ;;
esac
