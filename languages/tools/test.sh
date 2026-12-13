#!/usr/bin/env bash
# Exercise real archive verification and exact member extraction, without a network.
set -euo pipefail
here=$(cd -- "$(dirname -- "$0")" && pwd -P)
tmp=$(mktemp -d "${RUNNER_TEMP:-/tmp}/ci-tools-test.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
identity=$("$here/build.sh" --identity)
[[ $identity =~ ^[0-9a-f]{64}$ ]]
mkdir -p "$tmp/source/bin" "$tmp/install"
printf '%s\n' "$identity" > "$tmp/source/recipe-id"
printf '#!/bin/sh\necho fixture-cross\n' > "$tmp/source/bin/cross"
printf '#!/bin/sh\necho fixture-util\n' > "$tmp/source/bin/cross-util"
printf '#!/bin/sh\necho fixture-rg\n' > "$tmp/source/bin/rg"
tar -czf "$tmp/bundle.tar.gz" -C "$tmp/source" recipe-id bin
digest=$(sha256sum "$tmp/bundle.tar.gz" | cut -d' ' -f1)
"$here/extract.sh" "$tmp/bundle.tar.gz" "$digest" "$identity" "$tmp/install" cross rg
[[ $("$tmp/install/cross") == fixture-cross ]]
[[ $("$tmp/install/cross-util") == fixture-util ]]
[[ $("$tmp/install/rg") == fixture-rg ]]
if "$here/extract.sh" "$tmp/bundle.tar.gz" "$digest" "$(printf '%064d' 1)" "$tmp/install" cross; then
    echo 'Wrong recipe accepted' >&2; exit 1
fi
printf 'corrupt' >> "$tmp/bundle.tar.gz"
if "$here/extract.sh" "$tmp/bundle.tar.gz" "$digest" "$identity" "$tmp/install" cross; then
    echo 'Corrupt bundle accepted' >&2; exit 1
fi
[[ $("$tmp/install/cross") == fixture-cross ]]
# A verified archive with no companion cannot half-install a tool.
rm "$tmp/source/bin/cross-util"
printf '#!/bin/sh\necho replacement\n' > "$tmp/source/bin/cross"
tar -czf "$tmp/incomplete.tar.gz" -C "$tmp/source" recipe-id bin
digest=$(sha256sum "$tmp/incomplete.tar.gz" | cut -d' ' -f1)
if "$here/extract.sh" "$tmp/incomplete.tar.gz" "$digest" "$identity" "$tmp/install" cross; then
    echo 'Incomplete cross installation accepted' >&2; exit 1
fi
[[ $("$tmp/install/cross") == fixture-cross && $("$tmp/install/cross-util") == fixture-util ]]
echo 'Verified bundle identity, digest, member completeness and atomic extraction: PASS'

# A link or repeated selected member is not a valid immutable tool payload.
rm "$tmp/source/bin/rg"
ln -s cross "$tmp/source/bin/rg"
tar -czf "$tmp/links.tar.gz" -C "$tmp/source" recipe-id bin/rg
digest=$(sha256sum "$tmp/links.tar.gz" | cut -d ' ' -f 1)
if "$here/extract.sh" "$tmp/links.tar.gz" "$digest" "$identity" "$tmp/install" rg; then
    echo 'Symbolic link accepted as executable' >&2; exit 1
fi
rm "$tmp/source/bin/rg"
printf '#!/bin/sh\necho fixture-rg\n' > "$tmp/source/bin/rg"
tar -czf "$tmp/duplicate.tar.gz" -C "$tmp/source" recipe-id bin/rg bin/rg
digest=$(sha256sum "$tmp/duplicate.tar.gz" | cut -d ' ' -f 1)
if "$here/extract.sh" "$tmp/duplicate.tar.gz" "$digest" "$identity" "$tmp/install" rg; then
    echo 'Duplicate selected executable accepted' >&2; exit 1
fi
[[ $("$tmp/install/rg") == fixture-rg ]]
echo 'Multi-tool archive extraction and invalid member rejection: PASS'
