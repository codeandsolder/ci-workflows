#!/usr/bin/env bash
# Install from the exact published shared CI tool recipe, not an independent
# release version. A provider candidate can explicitly exercise its own recipe.
set -euo pipefail
[[ $# -ge 3 && ( $2 == --auto || $2 == --candidate || $2 == --published ) ]] || { echo 'usage: install-set.sh DESTINATION MODE TOOL...' >&2; exit 2; }
directory=$1
mode=$2
shift 2
tools=("$@")
here=$(cd -- "$(dirname -- "$0")" && pwd -P)
root=$(cd "$here/../.." && pwd -P)
builder="$here/build.sh"
declare -A available=() selected=()
while IFS= read -r tool; do available[$tool]=1; done < <("$builder" --list)
for tool in "${tools[@]}"; do
    [[ $tool =~ ^[a-z][a-z0-9-]*$ && ${available[$tool]+present} && ! ${selected[$tool]+present} ]] ||
        { echo "Unknown or duplicate CI tool: $tool" >&2; exit 2; }
    selected[$tool]=1
done
identity=$("$builder" --identity)
if [[ "$mode" != --published ]] && { [[ "$mode" == --candidate || -f "$root/.ci-tool-candidate" ]] ||
   [[ ${GITHUB_REPOSITORY:-} == codeandsolder/ci-workflows && -f ${GITHUB_WORKSPACE:-/nonexistent}/languages/tools/build.sh &&
      $identity == "$(bash "$GITHUB_WORKSPACE/languages/tools/build.sh" --identity)" ]]; }; then
    # Candidate validation occurs before a release can exist. This is not a
    # fallback for a missing consumer release. Reuse an already validated
    # candidate tool within the same job, e.g. for clone regression fixtures.
    mkdir -p "$directory"
    for tool in "${tools[@]}"; do
        if [[ -x "$directory/$tool" && -f "$directory/.recipe-$tool" &&
              $(<"$directory/.recipe-$tool") == "$identity" ]] &&
           [[ $tool != cross || -x "$directory/cross-util" ]]; then
            continue
        fi
        "$builder" --one "$tool" "$directory" >&2
        printf '%s\n' "$identity" > "$directory/.recipe-$tool"
    done
    realpath "$directory"
    exit
fi
[[ $(uname -s) == Linux && $(uname -m) == x86_64 ]] || { echo 'CI tool bundle requires Linux x86-64' >&2; exit 2; }
mkdir -p "$directory"
directory=$(realpath "$directory")
# Use job-local storage. Every extraction is verified against the release's
# immutable archive digest; never trust a separately cached executable.
bundle_root="${RUNNER_TEMP:-$(dirname "$directory")}/ci-tools/$identity"
mkdir -p "$bundle_root"
(
    flock -x 9
    archive="$bundle_root/ci-tools-linux-x86_64.tar.gz"
    metadata="$bundle_root/release.json"
    if [[ ! -s "$metadata" ]]; then
        tmp=$(mktemp "$bundle_root/.release.XXXXXXXX")
        trap 'rm -f -- "$tmp"' EXIT
        # Authenticated API requests avoid the small shared-IP anonymous quota
        # on hosted runners. Local managed gh also supplies its scoped app token.
        endpoint="repos/codeandsolder/ci-workflows/releases/tags/ci-tools-$identity"
        if ! command -v gh >/dev/null || ! gh api "$endpoint" > "$tmp"; then
            echo 'Authenticated release metadata unavailable; trying public metadata' >&2
            curl --fail --silent --show-error --retry 3 --connect-timeout 15 --max-time 60 \
                --proto '=https' --output "$tmp" "https://api.github.com/$endpoint"
        fi
        jq -e --arg tag "ci-tools-$identity" '.tag_name==$tag and .draft==false and .immutable==true' "$tmp" >/dev/null
        mv -T "$tmp" "$metadata"
    fi
    digest=$(jq -er '.assets | map(select(.name=="ci-tools-linux-x86_64.tar.gz")) | if length==1 then .[0].digest else error("missing bundle") end' "$metadata")
    [[ $digest =~ ^sha256:[0-9a-f]{64}$ ]]
    check() { printf '%s  %s\n' "${digest#sha256:}" "$1" | sha256sum --strict --check --status; }
    if [[ ! -f "$archive" ]] || ! check "$archive"; then
        tmp=$(mktemp "$bundle_root/.bundle.XXXXXXXX")
        trap 'rm -f -- "$tmp"' EXIT
        if ! curl --fail --location --silent --show-error --retry 3 --retry-all-errors \
            --connect-timeout 15 --max-time 180 --proto '=https' --proto-redir '=https' \
            --output "$tmp" "https://github.com/codeandsolder/ci-workflows/releases/download/ci-tools-$identity/ci-tools-linux-x86_64.tar.gz"; then
            echo 'Public asset download failed; trying authenticated GitHub download' >&2
            gh release download "ci-tools-$identity" --repo codeandsolder/ci-workflows \
                --pattern ci-tools-linux-x86_64.tar.gz --output "$tmp" --clobber
        fi
        check "$tmp"
        mv -T "$tmp" "$archive"
    fi
    "$here/extract.sh" "$archive" "${digest#sha256:}" "$identity" "$directory" "${tools[@]}"
) 9>"$bundle_root/lock"
realpath "$directory"
