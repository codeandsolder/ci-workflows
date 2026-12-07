#!/usr/bin/env bash
# Real Git repository and Cargo workspace, simulated exact OSV responses.
set -euo pipefail
here=$(cd -- "$(dirname -- "$0")" && pwd -P)
tmp=$(mktemp -d "${RUNNER_TEMP:-/tmp}/security-repair-test.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
mkdir "$tmp/bin" "$tmp/scratch" "$tmp/source"
git init -q --bare --initial-branch=main "$tmp/remote.git"
git -C "$tmp/remote.git" config uploadpack.allowFilter true
export GIT_CONFIG_GLOBAL="$tmp/git-config" GIT_CONFIG_NOSYSTEM=1
git config --file "$GIT_CONFIG_GLOBAL" user.name 'Security repair fixture'
git config --file "$GIT_CONFIG_GLOBAL" user.email 'fixture@example.invalid'
git config --file "$GIT_CONFIG_GLOBAL" "url.file://$tmp/remote.git.insteadOf" https://github.com/codeandsolder/security-fixture.git
git -C "$tmp/source" init -q --initial-branch=main
cat > "$tmp/source/Cargo.toml" <<'TOML'
[package]
name = "security-fixture"
version = "0.1.0"
edition = "2024"
TOML
mkdir -p "$tmp/source/src" "$tmp/source/imported"
printf 'pub fn fixture() {}\n' > "$tmp/source/src/lib.rs"
printf 'version = 4\n# vulnerable\n\n[[package]]\nname = "security-fixture"\nversion = "0.1.0"\n' > "$tmp/source/Cargo.lock"
printf 'version = 4\n# vulnerable\n' > "$tmp/source/imported/Cargo.lock"
git -C "$tmp/source" add --all
git -C "$tmp/source" commit -qm fixture
git -C "$tmp/source" push -q "$tmp/remote.git" main
export FIXTURE_ROOT="$tmp"
cat > "$tmp/bin/gh" <<'MOCK'
#!/usr/bin/env bash
set -euo pipefail
case "$1 $2" in
    'api repos/codeandsolder/security-fixture') echo main ;;
    'api repos/codeandsolder/security-fixture/git/ref/heads/main') git --git-dir="$FIXTURE_ROOT/remote.git" rev-parse main ;;
    'api repos/codeandsolder/security-fixture/rules/branches/main') printf '[{"type":"required_status_checks","parameters":{"required_status_checks":[{"context":"CI"}]}}]\n' ;;
    'pr list') printf '[]\n' ;;
    'issue list') : ;;
    'issue create') printf 'issue\n' >> "$FIXTURE_ROOT/actions"; echo 'https://example.invalid/issue/1' ;;
    'pr create') printf 'pr\n' >> "$FIXTURE_ROOT/actions"; echo 'https://example.invalid/pr/1' ;;
    'pr merge') printf 'automerge\n' >> "$FIXTURE_ROOT/actions" ;;
    *) echo "Unexpected gh command: $*" >&2; exit 2 ;;
esac
MOCK
cat > "$tmp/bin/scanner" <<'MOCK'
#!/usr/bin/env bash
set -euo pipefail
[[ $1 == anoint ]]
case "$2" in
    --help) echo --lockfile ;;
    --security-only)
        [[ $3 == --lockfile ]]
        if [[ $(cat "$4") == *'# vulnerable'* ]]; then
            printf '%s\n' '{"status":"complete","checked":1,"findings":[{"crate_name":"fixture","version":"1.0.0","advisories":[{"id":"OSV-TEST","informational":null}]}]}'
        else
            printf '%s\n' '{"status":"complete","checked":1,"findings":[]}'
        fi ;;
    --fix-security)
        [[ $3 == --manifest-path ]]
        sed -i 's/# vulnerable/# fixed/' "${4%Cargo.toml}Cargo.lock"
        printf '%s\n' '{"status":"complete","checked":1,"findings":[]}' ;;
    *) exit 2 ;;
esac
MOCK
chmod +x "$tmp/bin/"*
export PATH="$tmp/bin:$PATH"
"$here/security-repair.sh" "$tmp/bin/scanner" "$tmp/scratch" codeandsolder/security-fixture > "$tmp/dry.log"
[[ $(cat "$tmp/dry.log") == *'2 tracked lockfiles; 2 affected'* ]]
[[ ! -e "$tmp/actions" ]]
"$here/security-repair.sh" "$tmp/bin/scanner" "$tmp/scratch" --apply codeandsolder/security-fixture > "$tmp/apply.log"
[[ $(cat "$tmp/apply.log") == *'Created 1 verified repair PR'* ]]
[[ $(cat "$tmp/actions") == $'issue\npr\nautomerge' ]]
branch=$(git --git-dir="$tmp/remote.git" for-each-ref --format='%(refname)' refs/heads/automation)
[[ -n $branch ]]
[[ $(git --git-dir="$tmp/remote.git" diff --name-only main "$branch") == Cargo.lock ]]
[[ $(git --git-dir="$tmp/remote.git" show "$branch:Cargo.lock") == *'# fixed'* ]]
[[ $(git --git-dir="$tmp/remote.git" show "$branch:imported/Cargo.lock") == *'# vulnerable'* ]]
[[ -z $(find "$tmp/scratch" -mindepth 1 -print -quit) ]]
echo 'Fleet security repair: dry run, exact standalone audit, verified partial fix, issue, CI-gated PR and cleanup passed.'
