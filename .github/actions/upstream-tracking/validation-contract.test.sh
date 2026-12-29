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

# Privileged identity must remain confined to the post-validation publication job.
workflow=$(cat "$here/../../workflows/upstream-tracking.yml")
publish_job=$(sed -n '/^  publish:/,/^  release:/p' "$here/../../workflows/upstream-tracking.yml")
[[ $publish_job == *"environment: upstream-publication"* ]]
[[ $publish_job == *"contents: read"* && $publish_job != *"contents: write"* ]]
[[ $publish_job == *"ssh-key: "*'secrets.UPSTREAM_PUBLICATION_KEY'* ]]
[[ $publish_job == *"ssh-strict: true"* ]]
[[ $publish_job == *'github.ref == format('*'inputs.target-branch)'* ]]
[[ $publish_job == *'needs.validate.outputs.head != '* ]]
[[ $publish_job == *'if [[ -z "$PUBLICATION_KEY" ]]; then'* ]]
[[ ${workflow//"$publish_job"/} != *"UPSTREAM_PUBLICATION_KEY"* ]]
