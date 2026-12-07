#!/usr/bin/env bash
set -euo pipefail

# Pass the native executable or its verified bundle launcher.
module="$1"
for test in \
  policy-wasm/concurrency.test.mjs \
  policy-wasm/sccache.test.mjs \
  policy-wasm/quarantine.test.mjs \
  policy-wasm/checklist-labels.test.mjs \
  scripts/rust-release-review.test.mjs \
  scripts/runner-availability.test.mjs \
  scripts/renovate-quarantine-recheck.test.mjs \
  policy-wasm/clones.test.mjs; do
  node "$test" "$module"
done
