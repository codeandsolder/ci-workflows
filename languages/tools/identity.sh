#!/usr/bin/env bash
# The recipe, not an independently maintained version, selects the release.
set -euo pipefail
cd "$(dirname "$0")/../.."
{
    sha256sum languages/tools/{identity,build,package,extract,install,install-set,source-identity}.sh rust-toolchain.toml
    printf 'wgsl %s\n' "$(bash languages/tools/source-identity.sh languages/tools/wgsl)"
} | sha256sum | cut -d ' ' -f 1
