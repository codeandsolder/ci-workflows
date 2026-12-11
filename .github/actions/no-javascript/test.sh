#!/usr/bin/env bash
set -euo pipefail

here=$(cd -- "$(dirname -- "$0")" && pwd -P)
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
repo="$tmp/repo"
git init -q "$repo"
cd -- "$repo"
git config user.name "Policy fixture"
git config user.email "fixture@example.invalid"
mkdir -p src generated tests ci vendor
printf 'fn main() {}\n' > src/main.rs
printf 'generated/\n' > .gitignore
printf 'generated bindings\n' > generated/glue.js
printf 'untracked JS\n' > untracked.js
printf 'not a script\n' > src/script.js.md
git add .gitignore src
git commit -qm clean
bash "$here/check.sh" "$repo"

assert_rejected() {
    local expected=$1 status=0
    bash "$here/check.sh" "$repo" >"$tmp/log" 2>&1 || status=$?
    [[ "$status" == 1 ]] || { cat "$tmp/log"; return 1; }
    [[ $(<"$tmp/log") == *"$expected"* ]] || { cat "$tmp/log"; return 1; }
}

# TypeScript alone must fail; the JS linter/detector must not be a prerequisite.
printf 'export const x = 1;\n' > src/index.TSX
git add src/index.TSX
assert_rejected '1 tracked file(s)'
git rm -q -f src/index.TSX

# All recognized source extensions, including mixed case, test/CI paths,
# root-level dotfiles, checked-in generated files, and symlinks.
for path in root.JS .mjs ci/check.CJS tests/component.jsx src/a.ts src/b.MTS src/c.cts vendor/generated.tsx; do
    printf 'source\n' > "$path"
    git add -- "$path"
done
weird=$'tests/line\nbreak.js'
printf 'source\n' > "$weird"
git add -- "$weird"
ln -s src/main.rs link.js
git add link.js
assert_rejected '10 tracked file(s)'
git commit -qm "existing prohibited sources"
# This is a whole-repository gate, not a new-file-only regression check.
rm -- root.JS
assert_rejected '10 tracked file(s)'
git rm -q -f -- root.JS .mjs ci/check.CJS tests/component.jsx src/a.ts src/b.MTS src/c.cts vendor/generated.tsx "$weird" link.js
git commit -qm migrated
bash "$here/check.sh" "$repo"

# Git enumeration errors must fail closed, not masquerade as an empty index.
mkdir "$tmp/not-a-repo"
if bash "$here/check.sh" "$tmp/not-a-repo" >"$tmp/log" 2>&1; then
    cat "$tmp/log"
    exit 1
fi
[[ $(<"$tmp/log") != *'policy passed'* ]]
printf 'No-JavaScript policy regression passed.\n'
