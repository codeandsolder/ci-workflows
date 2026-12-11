#!/usr/bin/env bash
set -euo pipefail

# Pass either the freshly compiled WASI binary or the checked-in module manifest.
module="$1"
bash policy-wasm/boundary.test.sh "$module"

bash scripts/nightly-toolchain.test.sh "$module"
bash policy-wasm/ci-plan.test.sh "$module"
bash policy-wasm/cargo-affected.test.sh "$module"

bash scripts/rust-release-review.test.sh "$module"

bash policy-wasm/quarantine.test.sh "$module"

bash scripts/test-fleet-transport.sh "$module"
