#!/usr/bin/env bash
# Exact first-party tool build and test source inventory, independent of the
# checkout location and available in every sparse tool-recipe checkout.
set -euo pipefail
[[ $# == 1 ]]
cd -- "$1"
[[ -z $(find src fixtures ! -type f ! -type d -print -quit) ]]
{ printf '%s\0' Cargo.toml Cargo.lock; find src fixtures -type f -print0; } |
    LC_ALL=C sort -z | xargs -0 sha256sum -- | sha256sum | cut -d ' ' -f 1
