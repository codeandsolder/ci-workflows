#!/usr/bin/env bash
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
validation=$(sed -n '/^  validate:/,/^  publish:/p' "$here/../../workflows/upstream-tracking.yml")
for snippet in 'git show "HEAD:$VALIDATOR" > "$RUNNER_TEMP/validate-upstream.sh"' 'bash "$RUNNER_TEMP/validate-upstream.sh" "${args[@]}"' 'git diff --exit-code HEAD --' 'cargo-release-quarantine' 'setup-sccache'; do
    [[ $validation == *"$snippet"* ]]
done
[[ $validation == *'Run reviewed fork validation'*'Record exactly validated revision'* ]]
[[ ! $validation =~ strict-plan|run-strict|rust-skills2|clone-regression ]]
publication=$(sed -n '/^  publish:/,$p' "$here/../../workflows/upstream-tracking.yml")
[[ $publication == *"needs.validate.result == 'success'"* ]]
