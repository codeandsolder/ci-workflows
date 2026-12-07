#!/usr/bin/env bash
# The recipe, not an independently maintained version, selects the release.
set -euo pipefail
cd "$(dirname "$0")/../.."
sha256sum languages/tools/{identity,build,package,extract}.sh rust-toolchain.toml | sha256sum | cut -d' ' -f1
