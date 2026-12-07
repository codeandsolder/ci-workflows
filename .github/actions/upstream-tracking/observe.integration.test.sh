#!/usr/bin/env bash
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
git init -q -b main "$root/upstream"
git -C "$root/upstream" config user.name test
git -C "$root/upstream" config user.email test@example.invalid
echo base > "$root/upstream/file"
git -C "$root/upstream" add file
git -C "$root/upstream" commit -qm base
git clone -q --bare "$root/upstream" "$root/origin.git"
git clone -q "$root/origin.git" "$root/fork"
git -C "$root/fork" config url."file://$root/upstream".insteadOf https://github.com/example/project.git
echo new > "$root/upstream/new"
git -C "$root/upstream" add new
git -C "$root/upstream" commit -qm tip
tip=$(git -C "$root/upstream" rev-parse HEAD)
cd "$root/fork"
GITHUB_RUN_ID=12345 GITHUB_RUN_ATTEMPT=1 GITHUB_OUTPUT="$root/first" node "$here/observe.mjs" example/project main
test "$(sed -n 's/^status=//p' "$root/first")" = quarantined
git --git-dir="$root/origin.git" show automation/upstream-observations:observations.json | node -e '
  const d = JSON.parse(require("fs").readFileSync(0));
  if (d.observations.length !== 1 || d.observations[0].sha !== process.argv[1] || d.attemptRun.id !== 12345 || d.attemptRun.attempt !== 1) process.exit(1);
' "$tip"
state=$(git --git-dir="$root/origin.git" rev-parse automation/upstream-observations)
GITHUB_RUN_ID=12346 GITHUB_RUN_ATTEMPT=1 GITHUB_OUTPUT="$root/second" node "$here/observe.mjs" example/project main
test "$(sed -n 's/^status=//p' "$root/second")" = already-run
test "$(git --git-dir="$root/origin.git" rev-parse automation/upstream-observations)" = "$state"
test "$(git --git-dir="$root/origin.git" rev-parse main)" = "$(git rev-parse HEAD)"
echo 'Persistent observation state verified'

# A failed fetch has already claimed the day's attempt. The later no-op must
# not overwrite the failed attempt's identity, including on an Actions rerun.
git clone -q --bare "$root/upstream" "$root/failing-origin.git"
git clone -q "$root/failing-origin.git" "$root/failing-fork"
cd "$root/failing-fork"
git config url."file://$root/nonexistent".insteadOf https://github.com/example/project.git
if GITHUB_RUN_ID=23456 GITHUB_RUN_ATTEMPT=1 GITHUB_OUTPUT="$root/fail" node "$here/observe.mjs" example/project main; then
  echo 'Expected unreachable upstream to fail' >&2; exit 1
fi
failed_state=$(git --git-dir="$root/failing-origin.git" rev-parse automation/upstream-observations)
GITHUB_RUN_ID=23456 GITHUB_RUN_ATTEMPT=2 GITHUB_OUTPUT="$root/retry" node "$here/observe.mjs" example/project main
test "$(sed -n 's/^status=//p' "$root/retry")" = already-run
test "$(git --git-dir="$root/failing-origin.git" rev-parse automation/upstream-observations)" = "$failed_state"
git --git-dir="$root/failing-origin.git" show automation/upstream-observations:observations.json | node -e '
  const d = JSON.parse(require("fs").readFileSync(0));
  if (d.attemptRun.id !== 23456 || d.attemptRun.attempt !== 1 || d.observations.length !== 0) process.exit(1);
'
echo 'Failed attempt provenance verified across same-day rerun'
