#!/usr/bin/env bash
# Real Cargo metadata and Git changes, without any compilation.
set -euo pipefail
provider=$(cd -- "$(dirname -- "$0")/.." && pwd -P)
tmp=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/cargo-package-scope.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
cd "$tmp"
git init -q
git config user.name Fixture
git config user.email fixture@example.invalid
printf '[workspace]\nmembers=["app","dep","transitive","optional","dev","other","other/nested"]\nresolver="3"\n' > Cargo.toml
for package in app dep transitive optional dev other other/nested; do
    mkdir -p "$package/src"
    printf '[package]\nname="%s"\nversion="0.1.0"\nedition="2024"\n' "${package##*/}" > "$package/Cargo.toml"
    touch "$package/src/lib.rs"
done
cat >> app/Cargo.toml <<'TOML'
[dependencies]
dep = { path = "../dep" }
optional = { path = "../optional", optional = true }
[dev-dependencies]
dev = { path = "../dev" }
TOML
printf '[dependencies]\ntransitive = { path = "../transitive" }\n' >> dep/Cargo.toml
cargo generate-lockfile --offline
git add .
git commit -qm base
scope() { bash "$provider/policy-wasm/host.sh" cargo-package-scope app "$1" "$2"; }
change() {
    local path=$1 expected=$2
    printf '// change\n' >> "$path"
    git add -- "$path"
    git commit -qm "$path"
    [[ $(scope HEAD^ HEAD) == "$expected" ]]
}
[[ $(scope HEAD HEAD) == false ]]
change app/src/lib.rs true
change dep/src/lib.rs true
change transitive/src/lib.rs true
change optional/src/lib.rs true
change dev/src/lib.rs true
change other/src/lib.rs false
change other/nested/src/lib.rs false
change README.md true
change dep/extra.rs true
git mv dep/extra.rs other/moved.rs
git commit -qm move
[[ $(scope HEAD^ HEAD) == true ]]
if bash "$provider/policy-wasm/host.sh" cargo-package-scope unknown HEAD^ HEAD; then
    echo 'Unknown package accepted' >&2
    exit 1
fi
printf 'Cargo scope: direct, transitive, optional/dev, unrelated, global and rename selection passed.\n'
