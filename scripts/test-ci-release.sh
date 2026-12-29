#!/usr/bin/env bash
# Real Git histories with a fixture GitHub release/API transport.
set -euo pipefail
root=$(cd -- "$(dirname -- "$0")/.." && pwd -P)
tmp=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/ci-release-test.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
mkdir "$tmp/bin" "$tmp/repo" "$tmp/releases"
git -C "$tmp/repo" init -q -b main
git -C "$tmp/repo" config user.name fixture
git -C "$tmp/repo" config user.email fixture@example.invalid
commit() {
    git -C "$tmp/repo" commit --allow-empty -qm "$1"
    git -C "$tmp/repo" rev-parse HEAD
}
a=$(commit A)
b=$(commit B)
c=$(commit C)
git -C "$tmp/repo" branch ci-release "$a"
git -C "$tmp/repo" tag v0.0.100 "$a"
recipe=$(printf 'a%.0s' {1..64})
bundle="ci-tools-$recipe"
printf '%s\n' '{"tag_name":"v0.0.100","immutable":true,"draft":false}' > "$tmp/releases/v0.0.100"
jq -n --arg tag "$bundle" --arg digest "sha256:$recipe" '{tag_name:$tag,immutable:true,draft:false,assets:[{name:"ci-tools-linux-x86_64.tar.gz",digest:$digest}]}' > "$tmp/releases/$bundle"
cat > "$tmp/bin/gh" <<'MOCK'
#!/usr/bin/env bash
set -euo pipefail
fixture=$(cd "$(dirname "$0")/.." && pwd)
repo=$fixture/repo
git() { command git -C "$repo" "$@"; }
if [[ $1 == release ]]; then
    operation=$2 tag=$3
    shift 3
    case "$operation" in
        view) test -f "$fixture/releases/$tag" ;;
        create)
            while (( $# )); do
                if [[ $1 == --target ]]; then target=$2; shift; fi
                shift
            done
            git tag "$tag" "$target"
            jq -n --arg tag "$tag" '{tag_name:$tag,immutable:true,draft:false}' > "$fixture/releases/$tag"
            ;;
        *) exit 2 ;;
    esac
    exit
fi
[[ $1 == api ]]
endpoint=${2#repos/demo/provider/}
shift 2
case "$endpoint" in
    git/ref/heads/main) git rev-parse refs/heads/main ;;
    compare/*)
        pair=${endpoint#compare/}
        left=${pair%...*} right=${pair#*...}
        if [[ $left == "$right" ]]; then echo identical
        elif git merge-base --is-ancestor "$left" "$right"; then echo ahead
        elif git merge-base --is-ancestor "$right" "$left"; then echo behind
        else echo diverged; fi
        ;;
    git/matching-refs/heads/ci-release)
        if sha=$(git rev-parse --verify refs/heads/ci-release 2>/dev/null); then
            jq -n --arg sha "$sha" '[{ref:"refs/heads/ci-release",object:{type:"commit",sha:$sha}}]'
        else echo '[]'; fi
        ;;
    git/matching-refs/tags/v0.0.)
        git for-each-ref --format='%(refname) %(objectname)' 'refs/tags/v0.0.*' | jq -Rs '
          [split("\n")[]|select(length>0)|split(" ")|{ref:.[0],object:{type:"commit",sha:.[1]}}]|[.]'
        ;;
    releases/tags/*) cat "$fixture/releases/${endpoint#releases/tags/}" ;;
    git/ref/tags/*)
        sha=$(git rev-parse --verify "refs/tags/${endpoint#git/ref/tags/}")
        jq -n --arg sha "$sha" '{object:{type:"commit",sha:$sha}}'
        ;;
    git/refs/heads/ci-release|git/refs)
        method= target= force=
        while (( $# )); do
            case "$1" in
                --method) method=$2; shift ;;
                -f) case "$2" in sha=*) target=${2#sha=};; esac; shift ;;
                -F) force=$2; shift ;;
            esac
            shift
        done
        case "$method" in
            PATCH)
                [[ $force == force=false ]]
                old=$(git rev-parse refs/heads/ci-release)
                git merge-base --is-ancestor "$old" "$target"
                git update-ref refs/heads/ci-release "$target" "$old"
                ;;
            POST) git update-ref refs/heads/ci-release "$target" 0000000000000000000000000000000000000000 ;;
            *) exit 2 ;;
        esac
        ;;
    *) echo "Unexpected API request: $endpoint" >&2; exit 2 ;;
esac
MOCK
chmod +x "$tmp/bin/gh"
export PATH="$tmp/bin:$PATH"
promote() { bash "$root/scripts/publish-ci-release.sh" demo/provider "$1" "$recipe" "$2" "$tmp/missing-payload"; }
published() { git -C "$tmp/repo" rev-parse refs/heads/ci-release; }
tag() { git -C "$tmp/repo" rev-parse "refs/tags/v0.0.$1"; }
# Main has advanced past B. B is still a valid published ancestor.
promote "$b" 101
[[ $(published) == "$b" && $(tag 101) == "$b" ]]
# A later completed validation with an older run number cannot regress tags.
promote "$c" 99
[[ $(published) == "$c" && $(tag 102) == "$c" ]]
promote "$b" 999
[[ $(published) == "$c" ]]
if git -C "$tmp/repo" show-ref --verify --quiet refs/tags/v0.0.999; then exit 1; fi
# Recover when a previous invocation created the release but not the branch.
d=$(commit D)
git -C "$tmp/repo" tag v0.0.103 "$d"
printf '%s\n' '{"tag_name":"v0.0.103","immutable":true,"draft":false}' > "$tmp/releases/v0.0.103"
promote "$d" 200
[[ $(published) == "$d" && $(tag 103) == "$d" ]]
if git -C "$tmp/repo" show-ref --verify --quiet refs/tags/v0.0.200; then exit 1; fi
# Unreviewed history and invalid assets cannot mutate either published ref.
git -C "$tmp/repo" switch -qc orphan "$a"
bad=$(commit unrelated)
if promote "$bad" 201; then exit 1; fi
git -C "$tmp/repo" switch -q main
e=$(commit E)
jq '.immutable=false' "$tmp/releases/$bundle" > "$tmp/invalid"
mv "$tmp/invalid" "$tmp/releases/$bundle"
if promote "$e" 202; then exit 1; fi
[[ $(published) == "$d" ]]
if git -C "$tmp/repo" show-ref --verify --quiet refs/tags/v0.0.202; then exit 1; fi
echo 'Validated ancestor promotion, monotonic versions, partial publication recovery and refusal tests passed'
