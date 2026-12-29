#!/usr/bin/env bash
# Test the externally visible tree, verification and exact-head contracts
# against real Git history and an isolated local remote.
set -euo pipefail
root=$(cd -- "$(dirname -- "$0")/.." && pwd -P)
tmp=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/ci-bundle-tests.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
helper="$root/policy-wasm/bundle-candidate.sh"
# shellcheck source=policy-wasm/bundle-source-digest.sh
source "$root/policy-wasm/bundle-source-digest.sh"
mkdir -p "$tmp/checkout/policy-wasm/src/host" "$tmp/checkout/languages/wgsl" "$tmp/checkout/scripts"
cd "$tmp/checkout"
git init -q -b main
git config user.name Fixture
git config user.email fixture@example.invalid
cp "$root/scripts/prepare-renovate-bundles.sh" scripts/
cp "$root/policy-wasm/"{bundle-candidate,bundle-source-digest}.sh policy-wasm/
printf '[toolchain]\nchannel = "nightly-2026-12-03"\n' > rust-toolchain.toml
printf 'manifest\n' > policy-wasm/Cargo.toml
printf 'old lock\n' > policy-wasm/Cargo.lock
printf 'old shader lock\n' > languages/wgsl/Cargo.lock
for p in build.sh build-host.sh src/suite_types.rs src/impact_types.rs src/calendar.rs src/lib.rs src/host/main.rs; do
    printf 'fixture %s\n' "$p" > "policy-wasm/$p"
done
make_bundles() (
    cd policy-wasm
    local guest native
    guest=$(policy_source_digest guest)
    native=$(policy_source_digest native)
    # Opaque fixture payloads: verification must hash bytes, not execute them.
    printf 'guest %s\n' "$guest" | gzip -n > module.wasm.gz
    printf 'native %s\n' "$native" | gzip -n > host-linux-x86_64.gz
    jq -n --arg s "$guest" --arg h "$(gzip -dc module.wasm.gz | sha256sum | cut -d ' ' -f1)" \
        '{format:2,compiler:"nightly-2026-12-03",source_sha256:$s,wasm_sha256:$h}' > module.json
    jq -n --arg s "$native" --arg h "$(gzip -dc host-linux-x86_64.gz | sha256sum | cut -d ' ' -f1)" \
        '{format:1,compiler:"nightly-2026-12-03",source_sha256:$s,host_sha256:$h}' > host.json
)
make_bundles
git add .
git commit -qm base
ancestor=$(git rev-parse HEAD)
git switch -qc renovate/fixture
printf 'new lock\n' > policy-wasm/Cargo.lock
printf 'new shader lock\n' > languages/wgsl/Cargo.lock
git commit -qam 'grouped dependency update'
head=$(git rev-parse HEAD)
[[ $(bash "$helper" "$PWD" status "$ancestor" "$head") == stale ]]
make_bundles
git commit -qam 'previous generated bundles'
old_prepared=$(git rev-parse HEAD)
[[ $(bash "$helper" "$PWD" status "$ancestor" "$old_prepared") == current ]]

git switch -q main
printf 'reviewed host source update\n' >> policy-wasm/src/host/main.rs
make_bundles
git commit -qam 'new reviewed source and bundles'
base=$(git rev-parse HEAD)
# Generated conflicts are not input conflicts. Both grouped lockfile updates
# and the newly reviewed source must survive preparation.
[[ $(bash "$helper" "$PWD" status "$base" "$old_prepared") == stale ]]
bash "$helper" "$PWD" prepare "$base" "$old_prepared"
[[ $(<policy-wasm/Cargo.lock) == 'new lock' ]]
[[ $(<languages/wgsl/Cargo.lock) == 'new shader lock' ]]
[[ $(tail -n1 policy-wasm/src/host/main.rs) == 'reviewed host source update' ]]
git show "$base:policy-wasm/host-linux-x86_64.gz" | cmp - policy-wasm/host-linux-x86_64.gz
make_bundles
artifacts="$tmp/artifacts"
mkdir "$artifacts"
cp policy-wasm/{module.json,module.wasm.gz,host.json,host-linux-x86_64.gz} "$artifacts"
git reset --hard -q HEAD
commit=$(bash "$helper" "$PWD" commit "$base" "$old_prepared" "$artifacts")
git merge-base --is-ancestor "$old_prepared" "$commit"
git merge-base --is-ancestor "$base" "$commit"
[[ $(git show "$commit:policy-wasm/Cargo.lock") == 'new lock' ]]
[[ $(git show "$commit:languages/wgsl/Cargo.lock") == 'new shader lock' ]]
[[ $(git show "$commit:policy-wasm/src/host/main.rs" | tail -n1) == 'reviewed host source update' ]]
[[ $(bash "$helper" "$PWD" status "$base" "$commit") == current ]]
[[ $(bash "$helper" "$PWD" commit "$base" "$commit" "$artifacts") == "$commit" ]]
# Reject payload bytes, compiler identity and unrelated source edits.
cp "$artifacts/host-linux-x86_64.gz" "$tmp/native.gz"
printf 'wrong bytes' | gzip -n > "$artifacts/host-linux-x86_64.gz"
if bash "$helper" "$PWD" commit "$base" "$head" "$artifacts"; then exit 1; fi
cp "$tmp/native.gz" "$artifacts/host-linux-x86_64.gz"
cp "$artifacts/module.json" "$tmp/module.json"
jq '.compiler="nightly-2026-11-26"' "$tmp/module.json" > "$artifacts/module.json"
if bash "$helper" "$PWD" commit "$base" "$head" "$artifacts"; then exit 1; fi
cp "$tmp/module.json" "$artifacts/module.json"
git switch -qc bad "$head"
printf 'unreviewed source\n' >> policy-wasm/src/lib.rs
git commit -qam 'unrelated source change'
if bash "$helper" "$PWD" status "$base" "$(git rev-parse HEAD)"; then exit 1; fi
git switch -qc conflict "$base"
printf 'conflicting lock\n' > policy-wasm/Cargo.lock
git commit -qam conflict
if bash "$helper" "$PWD" status "$(git rev-parse HEAD)" "$head"; then exit 1; fi
git switch -q main
# Real Git publication: a generated commit is a fast-forward of the exact
# candidate and preserves reviewed base ancestry. An intervening push must
# invalidate a stale lease, even if the API snapshot had been valid.
git clone -q --bare . "$tmp/remote"
git --git-dir="$tmp/remote" update-ref refs/heads/renovate/fixture "$old_prepared"
git push -q --force-with-lease="refs/heads/renovate/fixture:$old_prepared" "$tmp/remote" "$commit:refs/heads/renovate/fixture"
[[ $(git --git-dir="$tmp/remote" rev-parse refs/heads/renovate/fixture) == "$commit" ]]
if git push -q --force-with-lease="refs/heads/renovate/fixture:$old_prepared" "$tmp/remote" "$head:refs/heads/renovate/fixture"; then exit 1; fi
[[ $(git --git-dir="$tmp/remote" rev-parse refs/heads/renovate/fixture) == "$commit" ]]
echo 'Bundle candidate merge, verification, no-op and publication lease tests passed'

# Drive the actual controller through its API boundary. Only the API transport
# is faked; the candidate is fetched, merged, verified and pushed using Git.
git --git-dir="$tmp/remote" update-ref refs/heads/renovate/fixture "$old_prepared"
git --git-dir="$tmp/remote" config uploadpack.allowFilter true
git --git-dir="$tmp/remote" config receive.denyNonFastForwards true
mkdir "$tmp/bin" "$tmp/home"
cat > "$tmp/bin/gh" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
fixture=$(cd "$(dirname "$0")/.." && pwd)
repo=codeandsolder/ci-workflows
if [[ $1 == workflow && $2 == run ]]; then
    printf '%s\n' "$*" >> "$fixture/dispatch.log"
    exit
fi
[[ $1 == api ]]
case "${2#repos/$repo/}" in
    git/ref/heads/main)
        jq -n --arg sha "$(git --git-dir="$fixture/remote" rev-parse refs/heads/main)" '{object:{sha:$sha}}' ;;
    pulls/1)
        jq -n --arg repo "$repo" --arg sha "$(git --git-dir="$fixture/remote" rev-parse refs/heads/renovate/fixture)" \
          '{state:"open",draft:false,user:{login:"renovate[bot]"},head:{repo:{full_name:$repo},ref:"renovate/fixture",sha:$sha},base:{repo:{full_name:$repo},ref:"main",sha:"stale-api-base"}}' ;;
    pulls/1/files\?*)
        printf '%s\n' '[[{"filename":"policy-wasm/Cargo.lock","status":"modified"},{"filename":"languages/wgsl/Cargo.lock","status":"modified"}]]' ;;
    actions/workflows/prepare-policy-bundles.yml/runs\?*)
        cat "$fixture/runs.json" ;;
    actions/runs/10/artifacts\?*)
        cat "$fixture/artifacts.json" ;;
    actions/artifacts/20/zip)
        cat "$fixture/artifact.zip" ;;
    *) echo "Unexpected API request: $*" >&2; exit 1 ;;
esac
SH
chmod +x "$tmp/bin/gh"
printf '%s\n' '[{"workflow_runs":[]}]' > "$tmp/runs.json"
(
    # Isolate all configuration, credentials and network access to the fixture.
    export HOME="$tmp/home" PATH="$tmp/bin:$PATH" GIT_CONFIG_NOSYSTEM=1
    git config --global "url.file://$tmp/remote.insteadOf" https://github.com/codeandsolder/ci-workflows.git
    git config --global protocol.file.allow always
    controller=scripts/prepare-renovate-bundles.sh
    remote_head() { git --git-dir="$tmp/remote" rev-parse refs/heads/renovate/fixture; }
    result=$(bash "$controller" --pr=1)
    [[ $result == *'would-dispatch'* ]]
    test ! -e "$tmp/dispatch.log"
    result=$(bash "$controller" --pr=1 --apply)
    [[ $result == *'dispatch read-only'* ]]
    [[ $(wc -l < "$tmp/dispatch.log") == 1 ]]
    jq -n --arg head "$old_prepared" --arg base "$base" '
      [{workflow_runs:[{id:10,display_title:("policy-bundles 1 "+$head+" "+$base),
      event:"workflow_dispatch",head_branch:"main",head_sha:$base,
      head_repository:{full_name:"codeandsolder/ci-workflows"},status:"in_progress"}]}]
    ' > "$tmp/runs.json"
    result=$(bash "$controller" --pr=1 --apply)
    [[ $result == *'exact candidate build is active'* ]]
    [[ $(wc -l < "$tmp/dispatch.log") == 1 ]]
    jq '.[0].workflow_runs[0] |= (.status="completed" | .conclusion="success" | .updated_at="2026-12-01T00:00:00Z")' "$tmp/runs.json" > "$tmp/done.json"
    mv "$tmp/done.json" "$tmp/runs.json"
    jq -n --arg name "policy-bundles-$old_prepared-$base" '[{artifacts:[{id:20,name:$name,expired:false}]}]' > "$tmp/artifacts.json"
    # Malformed artifact inventories must not mutate the remote.
    printf 'unexpected' > "$artifacts/unexpected"
    (cd "$artifacts"; zip -q "$tmp/artifact.zip" ./*)
    if bash "$controller" --pr=1 --apply; then exit 1; fi
    [[ $(remote_head) == "$old_prepared" ]]
    rm "$artifacts/unexpected" "$tmp/artifact.zip"
    (cd "$artifacts"; zip -q "$tmp/artifact.zip" ./*)
    result=$(bash "$controller" --pr=1)
    [[ $result == *'would-publish verified bundles'* ]]
    [[ $(remote_head) == "$old_prepared" ]]
    result=$(bash "$controller" --pr=1 --apply)
    [[ $result == *'publish verified bundles'* ]]
    published=$(remote_head)
    [[ $published != "$old_prepared" ]]
    # Compare complete trees, not implementation-specific commit timestamps.
    git fetch -q "file://$tmp/remote" refs/heads/renovate/fixture
    [[ $(git rev-parse "$published^{tree}") == "$(git rev-parse "$commit^{tree}")" ]]
    result=$(bash "$controller" --pr=1 --apply)
    [[ $result == *'bundles already current'* ]]
    [[ $(remote_head) == "$published" && $(wc -l < "$tmp/dispatch.log") == 1 ]]
)
echo 'Actual controller dry-run, dispatch, artifact validation, publication and no-op tests passed'
