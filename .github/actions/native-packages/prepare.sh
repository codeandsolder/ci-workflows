#!/usr/bin/env bash
# Project runtime packages have one declaration for managed and hosted native
# builds. Explicit workflow apt-packages remain host prerequisites.
set -euo pipefail
[[ $# == 3 ]] || { echo 'Usage: prepare.sh hosted|managed MANIFEST HOST_PACKAGES' >&2; exit 64; }
mode=$1
manifest=$2
host_packages=$3
case "$mode" in hosted|managed) ;; *) exit 64 ;; esac
fail() { printf '%s\n' "$*" >&2; exit 65; }
normalize() {
    local manifest=$1 line name digest url extra canonical
    declare -A seen=()
    [[ -f $manifest && -r $manifest ]] || fail "Cannot read runtime package manifest: $manifest"
    while IFS= read -r line || [[ -n $line ]]; do
        line=${line%%#*}
        read -r name digest url extra <<< "$line"
        [[ -n $name ]] || continue
        [[ $name =~ ^[a-z0-9][a-z0-9+.-]+$ ]] || fail "Invalid Debian package name in $manifest: $name"
        canonical=$name
        if [[ -n $digest || -n $url || -n $extra ]]; then
            [[ $digest =~ ^sha256:[0-9a-f]{64}$ && $url =~ ^https://[a-zA-Z0-9._~:/%+@=-]+\.deb$ && -z $extra ]] || fail "Invalid pinned Debian archive declaration in $manifest: $line"
            canonical="$name $digest $url"
        fi
        [[ ! ${seen[$name]+present} || ${seen[$name]} == "$canonical" ]] || fail "Conflicting declarations for package $name"
        seen[$name]=$canonical
    done < "$manifest"
    if ((${#seen[@]})); then printf '%s\n' "${seen[@]}" | LC_ALL=C sort; fi
}
requested=()
declare -A pinned_versions=()
scratch=''
trap 'if [[ -n $scratch ]]; then rm -rf -- "$scratch"; fi' EXIT
if [[ -n $manifest && ( -e $manifest || -L $manifest ) ]]; then
    if [[ $mode == managed ]]; then
        # Use the same entrypoint as Cargo. It handles image selection,
        # automatic fleet provisioning and mount validation without exposing
        # catalog/broker internals to the workflow provider.
        resolved=$(realpath -m -- "$manifest")
        project=$(dirname -- "$resolved")
        # Match the installed runtime: roots returns NUL-delimited working
        # and project roots. Only the latter owns the package declaration.
        scratch=$(mktemp -d)
        sccache-runtime-profile roots /usr/local/bin/sccache "$(pwd -P)" "$project" > "$scratch/roots"
        mapfile -d '' -t roots < "$scratch/roots"
        [[ ${#roots[@]} == 2 ]] || fail "Invalid runtime repository roots"
        [[ $resolved == "${roots[1]}/.sccache-runtime-packages" ]] || fail "Not the project's canonical runtime manifest: $manifest"
        sccache-runtime --project-dir "$project" --offline -- true
    else
        normalized=$(normalize "$manifest")
        if [[ -n $normalized ]]; then
            while read -r name digest url; do
                if [[ -z $digest ]]; then requested+=("$name"); continue; fi
                if [[ -z $scratch ]]; then scratch=$(mktemp -d); chmod 755 "$scratch"; fi
                archive=$scratch/$name.deb
                # GitHub's release-asset proxy can return nonstandard transient
                # statuses (e.g. 618), outside curl's default retry set.
                # Retry the same immutable URL, never substitute an archive.
                curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' \
                    --retry 3 --retry-all-errors --connect-timeout 15 --max-time 300 --retry-max-time 300 \
                    --output "$archive" "$url"
                printf '%s  %s\n' "${digest#sha256:}" "$archive" | sha256sum -c -
                [[ $(dpkg-deb -f "$archive" Package) == "$name" ]] || fail "Archive package name differs from $name"
                pinned_versions[$name]=$(dpkg-deb -f "$archive" Version)
                requested+=("$archive")
            done <<< "$normalized"
        fi
    fi
fi
read -r -a host <<< "$host_packages"
if ((${#requested[@]} + ${#host[@]})); then
    sudo apt-get update
    if ((${#requested[@]})); then sudo apt-get install -y --no-install-recommends -- "${requested[@]}"; fi
    if ((${#host[@]})); then sudo apt-get install -y -- "${host[@]}"; fi
fi

for name in "${!pinned_versions[@]}"; do
    [[ $(dpkg-query -W -f='${Version}' -- "$name") == "${pinned_versions[$name]}" ]] || fail "Installed package version differs from pinned archive: $name"
done
