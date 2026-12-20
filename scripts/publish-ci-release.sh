#!/usr/bin/env bash
# Called only by successful, serialized default-branch provider validation.
set -euo pipefail
[[ $# == 5 ]] || { echo 'usage: publish-ci-release.sh REPO REVISION RECIPE RUN_NUMBER PAYLOAD' >&2; exit 2; }
repo=$1 revision=$2 recipe=$3 run_number=$4 payload=$5
[[ $repo =~ ^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$ && $revision =~ ^[0-9a-f]{40}$ && $recipe =~ ^[0-9a-f]{64}$ && $run_number =~ ^[1-9][0-9]{0,8}$ ]] || exit 2
die() { echo "$*" >&2; exit 1; }
sha() { [[ $1 =~ ^[0-9a-f]{40}$ ]]; }
relation() {
    if [[ $1 == "$2" ]]; then echo identical; return; fi
    local status
    status=$(gh api "repos/$repo/compare/$1...$2" --jq .status) || exit 1
    case "$status" in ahead|behind|diverged|identical) echo "$status";; *) die 'Invalid comparison result';; esac
}
main_ancestor() {
    local main status
    main=$(gh api "repos/$repo/git/ref/heads/main" --jq .object.sha) || exit 1
    sha "$main" || die 'Invalid main revision'
    status=$(relation "$revision" "$main") || exit 1
    [[ $status == ahead || $status == identical ]] || die 'Validated revision is no longer an ancestor of main'
}
main_ancestor
bundle="ci-tools-$recipe"
asset=ci-tools-linux-x86_64.tar.gz
if ! gh release view "$bundle" --repo "$repo" >/dev/null 2>&1; then
    [[ -s $payload ]] || die 'Missing validated tool payload'
    gh release create "$bundle" "$payload" --repo "$repo" --target "$revision" \
      --title "Shared CI tools $recipe" --notes "Validated tool bundle for provider $revision." --latest=false
fi
gh api "repos/$repo/releases/tags/$bundle" | jq -e --arg tag "$bundle" --arg asset "$asset" '
    .tag_name==$tag and .immutable==true and .draft==false and
    ([.assets[] | select(.name==$asset and (.digest|test("^sha256:[0-9a-f]{64}$")))] | length==1)
' >/dev/null
# A validated ancestor is useful even if newer main commits are queued.
# Never roll the published branch back or promote a divergent history.
published=$(gh api "repos/$repo/git/matching-refs/heads/ci-release" | jq -er '
    map(select(.ref=="refs/heads/ci-release")) |
    if length==0 then "" elif length==1 and .[0].object.type=="commit" then .[0].object.sha else error("invalid release ref") end
')
if [[ -n $published ]]; then
    sha "$published" || die 'Invalid published revision'
    case "$(relation "$published" "$revision")" in
        identical|behind) echo 'Validated revision already published or superseded'; exit ;;
        ahead) ;;
        *) die 'Published revision diverges from candidate' ;;
    esac
fi
# Version tags are also monotonic. A later validation of an older commit may
# have a larger workflow run number; numbering must follow release ancestry,
# not the order in which the workflow happened to be dispatched.
latest=$(gh api "repos/$repo/git/matching-refs/tags/v0.0." --paginate --slurp | jq -ce '
    [.[][] | select(.ref|test("^refs/tags/v0\\.0\\.[1-9][0-9]{0,8}$"))] |
    sort_by(.ref|split(".")[-1]|tonumber) | last // null
')
number=$run_number
if [[ $latest != null ]]; then
    last_ref=$(jq -er .ref <<<"$latest")
    last_sha=$(jq -er 'select(.object.type=="commit")|.object.sha' <<<"$latest")
    sha "$last_sha" || die 'Invalid release tag revision'
    last_number=${last_ref##*.}
    case "$(relation "$last_sha" "$revision")" in
        identical) number=$last_number ;; # recover from release creation before branch update
        ahead) (( number > last_number )) || number=$((last_number+1)) ;;
        behind) echo 'A newer provider version already exists'; exit ;;
        *) die 'Versioned provider release diverges from candidate' ;;
    esac
fi
tag="v0.0.$number"
if ! gh release view "$tag" --repo "$repo" >/dev/null 2>&1; then
    gh release create "$tag" --repo "$repo" --target "$revision" \
      --title "Shared CI $tag" --notes "Validated tool bundle: $bundle."
fi
gh api "repos/$repo/releases/tags/$tag" | jq -e --arg tag "$tag" '
    .tag_name==$tag and .immutable==true and .draft==false
' >/dev/null
gh api "repos/$repo/git/ref/tags/$tag" | jq -e --arg sha "$revision" '.object.type=="commit" and .object.sha==$sha' >/dev/null
main_ancestor
if [[ -n $published ]]; then
    gh api "repos/$repo/git/refs/heads/ci-release" --method PATCH -f sha="$revision" -F force=false >/dev/null
else
    gh api "repos/$repo/git/refs" --method POST -f ref=refs/heads/ci-release -f sha="$revision" >/dev/null
fi
echo "Published validated provider $revision as $tag"
