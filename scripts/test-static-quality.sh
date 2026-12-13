#!/usr/bin/env bash
# A positive fixture and independent failures exercise the actual shared tools.
set -euo pipefail
provider=$(cd -- "$(dirname -- "$0")/.." && pwd -P)
tmp=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/static-quality.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
mkdir "$tmp/repo"
cd "$tmp/repo"
git init -q
printf 'title = "Example"\n' > example.toml
printf 'Correct spelling.\n' > README.md
git add .
run() { bash "$provider/scripts/static-quality.sh" "$tmp/repo" "$tmp/tools" "$@"; }
reject() {
    if run "$@"; then echo 'Invalid static source accepted' >&2; exit 1; fi
}
run true true 'rg -q Example example.toml'
printf 'title="Example"\n' > example.toml
reject true false ''
printf 'title = "Example"\n' > example.toml
printf 'teh example\n' > README.md
reject false true ''
reject false false 'exit 1'
# A static command must not hide Rust compilation inside a local script.
printf '#!/usr/bin/env bash\ncargo build --locked\n' > compile.sh
git add compile.sh
reject false false 'bash compile.sh'
reject false false 'cargo check --locked'
reject false false 'bash missing-script.sh'
run false false 'cargo fmt --version'
echo 'Static quality: formatting, spelling and caller validation passed.'
