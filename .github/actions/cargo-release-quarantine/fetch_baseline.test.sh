#!/usr/bin/env bash
set -euo pipefail
script=$(cd -- "$(dirname -- "$0")" && pwd -P)/fetch_baseline.sh
scratch=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/quarantine-fetch.XXXXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
author() {
    git -C "$1" config user.name "Quarantine Regression"
    git -C "$1" config user.email quarantine@example.invalid
    git -C "$1" config commit.gpgsign false
}
git init -q -b main "$scratch/subsource"
author "$scratch/subsource"
printf 'fixture\n' > "$scratch/subsource/fixture.txt"
git -C "$scratch/subsource" add fixture.txt
git -C "$scratch/subsource" commit -qm 'available submodule revision'
git clone --bare -q "$scratch/subsource" "$scratch/submodule.git"
git init -q -b main "$scratch/source"
author "$scratch/source"
git -C "$scratch/source" -c protocol.file.allow=always submodule add -q "$scratch/submodule.git" resources
git -C "$scratch/source" commit -qam 'caller with available resources'
git -C "$scratch/source" branch head
git -C "$scratch/source" update-index --cacheinfo '160000,ffffffffffffffffffffffffffffffffffffffff,resources'
git -C "$scratch/source" commit -qm 'historical unavailable submodule'
baseline=$(git -C "$scratch/source" rev-parse HEAD)
git -C "$scratch/source" checkout -q head
git clone --bare -q "$scratch/source" "$scratch/super.git"
checkout() {
    local name=$1
    git clone -q --depth 1 -b head "file://$scratch/super.git" "$scratch/$name"
    git -C "$scratch/$name" -c protocol.file.allow=always submodule update --init -q resources
    git -C "$scratch/$name" config fetch.recurseSubmodules on-demand
    if git -C "$scratch/$name" cat-file -e "$baseline^{commit}" 2>/dev/null; then
        echo 'Baseline unexpectedly present before historical fetch' >&2
        exit 1
    fi
}
checkout broken
if git -C "$scratch/broken" -c protocol.file.allow=always fetch --no-tags origin "$baseline" > "$scratch/broken.log" 2>&1; then
    echo 'Recursive fetch unexpectedly succeeded' >&2
    exit 1
fi
jq -eRs 'contains("not our ref")' "$scratch/broken.log" >/dev/null
checkout fixed
cd "$scratch/fixed"
bash "$script" "$baseline"
git cat-file -e "$baseline^{commit}"
[[ $(git rev-parse HEAD) == "$(git -C "$scratch/source" rev-parse head)" ]]
git remote set-url origin "file://$scratch/missing.git"
[[ $(bash "$script" "$baseline") == *"present locally"* ]]
echo 'Baseline fetch: no recursive submodule fetch, immutable HEAD, offline reuse: PASS'
