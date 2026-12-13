#!/usr/bin/env bash
# Build the release payload, or a single tool while validating a provider candidate.
# The build recipe is the sole version owner; Renovate updates release tags and
# their asset digests together, and tracks locked first-party Git inputs.
set -euo pipefail
here=$(cd -- "$(dirname -- "$0")" && pwd -P)
root=$(cd "$here/../.." && pwd -P)
mode=${1:?usage: build.sh --identity|--list|--info TOOL|--one TOOL DIRECTORY|--all DIRECTORY}
shift
if [[ $mode == --identity ]]; then
    exec "$here/identity.sh"
    exit
fi
selection=''
destination=''
case "$mode" in
    --list) [[ $# == 0 ]] ;;
    --info) [[ $# == 1 ]]; selection=$1 ;;
    --one) [[ $# == 2 ]]; selection=$1; destination=$2 ;;
    --all) [[ $# == 1 ]]; destination=$1 ;;
    *) exit 2 ;;
esac
if [[ -n $destination ]]; then
    [[ $(uname -s) == Linux && $(uname -m) == x86_64 ]] || { echo 'CI bundle requires Linux x86-64' >&2; exit 2; }
    mkdir -p -- "$destination"
    destination=$(realpath -- "$destination")
fi
found=false
matches() { [[ $mode == --all || $selection == "$1" ]]; }
release() {
    local tool=$1 repository=$2 tag=$3 checksum=$4 asset=$5
    shift 5
    if [[ $mode == --list ]]; then printf '%s\n' "$tool"; return; fi
    if ! matches "$tool"; then return; fi
    found=true
    if [[ $mode == --info ]]; then printf '%s\t%s\t%s\n' "$repository" "$tag" "$checksum"; return; fi
    local version=${tag#v} member archive tmp executable entry basename
    version=${version#oxlint_v}
    version=${version#cargo-nextest-}
    asset=${asset//\{tag\}/$tag}
    asset=${asset//\{version\}/$version}
    [[ $checksum =~ ^[0-9a-f]{64}$ && $asset != */* ]]
    tmp=$(mktemp -d "$destination/.build.XXXXXXXX")
    (
        trap 'rm -rf -- "$tmp"' EXIT
        archive="$tmp/$asset"
        curl --fail --location --silent --show-error --retry 3 --retry-all-errors \
            --connect-timeout 15 --max-time 180 --proto '=https' --proto-redir '=https' \
            --output "$archive" "https://github.com/$repository/releases/download/$tag/$asset"
        printf '%s  %s\n' "$checksum" "$archive" | sha256sum --strict --check --status
        for entry in "$@"; do
            executable=${entry%%:*}
            basename=${entry##*:}
            case "$asset" in
                *.tar.gz|*.tar.xz)
                    # Extract exactly one regular executable by basename, never
                    # unpack arbitrary paths or links into the destination.
                    mapfile -t members < <(tar -tf "$archive" | awk -F/ -v name="$basename" '$NF == name')
                    [[ ${#members[@]} == 1 ]] || { echo "Expected exactly one $basename in $asset" >&2; exit 1; }
                    member=${members[0]}
                    tar -xOf "$archive" -- "$member" > "$tmp/$executable"
                    [[ -s "$tmp/$executable" ]]
                    install -m 755 "$tmp/$executable" "$destination/$executable"
                    ;;
                *.gz)
                    [[ $# == 1 ]]
                    gzip -dc "$archive" > "$tmp/$executable"
                    install -m 755 "$tmp/$executable" "$destination/$executable"
                    ;;
                *) [[ $# == 1 ]]; install -m 755 "$archive" "$destination/$executable" ;;
            esac
        done
    )
}
git_tool() {
    local tool=$1 repository=$2 branch=$3 revision=$4
    if [[ $mode == --list ]]; then printf '%s\n' "$tool"; return; fi
    if ! matches "$tool"; then return; fi
    found=true
    if [[ $mode == --info ]]; then printf '%s\t%s\t%s\n' "$repository" "$branch" "$revision"; return; fi
    [[ $revision =~ ^[0-9a-f]{40}$ ]]
    : "${RUSTC_WRAPPER:?mandatory managed sccache required to build CI tools}"
    local tmp channel
    channel=$(sed -n 's/^channel = "\(.*\)"$/\1/p' "$root/rust-toolchain.toml")
    [[ $channel =~ ^nightly-[0-9]{4}-[0-9]{2}-[0-9]{2}$ ]]
    tmp=$(mktemp -d "$destination/.build.XXXXXXXX")
    (
        trap 'rm -rf -- "$tmp"' EXIT
        cargo "+$channel" install --locked --git "$repository" --rev "$revision" \
            --root "$tmp/install" --target-dir "$tmp/target" "$tool" >&2
        install -m 755 "$tmp/install/bin/$tool" "$destination/$tool"
    )
}
local_tool() {
    local tool=$1 directory=$2 binary=$3
    if [[ $mode == --list ]]; then printf '%s\n' "$tool"; return; fi
    if ! matches "$tool"; then return; fi
    found=true
    if [[ $mode == --info ]]; then
        printf 'local\t%s\t%s\n' "$directory" "$(bash "$here/source-identity.sh" "$root/$directory")"
        return
    fi
    : "${RUSTC_WRAPPER:?mandatory managed sccache required to build CI tools}"
    local tmp channel
    channel=$(sed -n 's/^channel = "\(.*\)"$/\1/p' "$root/rust-toolchain.toml")
    [[ $channel =~ ^nightly-[0-9]{4}-[0-9]{2}-[0-9]{2}$ ]]
    tmp=$(mktemp -d "$destination/.build.XXXXXXXX")
    (
        trap 'rm -rf -- "$tmp"' EXIT
        cargo "+$channel" build --locked --release --manifest-path "$root/$directory/Cargo.toml" --target-dir "$tmp/target" --bin "$binary" >&2
        install -m 755 "$tmp/target/release/$binary" "$destination/$tool"
    )
}
local_tool wgsl-quality languages/tools/wgsl shared-ci-wgsl-quality
release taplo tamasfe/taplo 0.10.0 8fe196b894ccf9072f98d4e1013a180306e17d244830b03986ee5e8eabeb6156 'taplo-linux-x86_64.gz' taplo
release typos crate-ci/typos v1.53.0 e9f7ad767336661a22b4977e929bdb8fef3d3d1ddb630e0cace651058e762681 'typos-{tag}-x86_64-unknown-linux-musl.tar.gz' typos
release rg BurntSushi/ripgrep 16.0.0 54268ab4643c00a290a29b0086066d64b3f56236dd805ec64629a86f9bd29fd0 'ripgrep-{tag}-x86_64-unknown-linux-musl.tar.gz' rg
release shellcheck koalaman/shellcheck v0.12.0 28827970d4166f58329182a0593f506ea54b40e34f18414ff43392baff9dc754 'shellcheck-{tag}.linux.x86_64.tar.xz' shellcheck
release shfmt mvdan/sh v3.15.0 f2492d84c0608cccadabf7b1f94f0b669352f17c5d19ecac5f1418b6835f5e41 'shfmt_{tag}_linux_amd64' shfmt
release oxlint oxc-project/oxc oxlint_v1.97.0 4bec99880b5826776df4e1bf46f51c80258bd4807281e4bd6a0dba4212dbcef2 'oxlint-x86_64-unknown-linux-gnu.tar.gz' oxlint:oxlint-x86_64-unknown-linux-gnu
release actionlint rhysd/actionlint v1.7.12 8aca8db96f1b94770f1b0d72b6dddcb1ebb8123cb3712530b08cc387b349a3d8 'actionlint_{version}_linux_amd64.tar.gz' actionlint
release cross cross-rs/cross v0.2.5 a486cefa6cb486971b97be321ea9dfc2e90c1979550295314a368f53fab6d588 'cross-x86_64-unknown-linux-musl.tar.gz' cross cross-util
release cargo-hack taiki-e/cargo-hack v0.6.48 8d9e71d81bba44935eaa5fb057528bf8ed6883d43774b19129be28a7c80feaf5 'cargo-hack-x86_64-unknown-linux-musl.tar.gz' cargo-hack
release cargo-nextest nextest-rs/nextest cargo-nextest-0.9.152 d039b43c3e0958441b6ad0a39c8884d018b3d2e8fb9928f209074b1100b5e17a '{tag}-x86_64-unknown-linux-gnu.tar.gz' cargo-nextest
release cargo-llvm-cov taiki-e/cargo-llvm-cov v0.9.4 d01fe75620737e7319bedcee93cd3a44d312ed0c0702cff6d4ea3e1a1f98b482 'cargo-llvm-cov-x86_64-unknown-linux-gnu.tar.gz' cargo-llvm-cov
release doppelscan CMaintz/doppelscan v0.10.0 75a52509dadd6438bc404c77284b979adaed40d831ecff3b81cb8d4f99632937 'doppelscan-{tag}-x86_64-unknown-linux-gnu.tar.gz' doppelscan
release cargo-deny EmbarkStudios/cargo-deny 0.22.3 f035cdae94653ba549241b4ef9e442b35649e9f7f5c1ee462381571763a9ff8c 'cargo-deny-{tag}-x86_64-unknown-linux-musl.tar.gz' cargo-deny
release cargo-machete bnjbvr/cargo-machete v0.10.1 785d381985140ffa172246d82089adeb7f2eb9c774d961c48f77a4494023afb5 'cargo-machete-{tag}-x86_64-unknown-linux-musl.tar.gz' cargo-machete
git_tool cargo-apk https://github.com/rust-mobile/cargo-apk.git cargo-apk-0.9.7 0f47f04442d7667ce021a27404f4d57dd25aa549
git_tool cargo-anoint https://github.com/codeandsolder/cargo-anoint.git ci-tool-source 6148cfe1e167bd2b7e36a2d060eeefbce75db32e
git_tool cargo-affected https://github.com/codeandsolder/cargo-affected.git main 18fedf22175d79aee4a57b71498f873a96e08f01

if [[ $mode == --list ]]; then exit; fi
[[ $found == true ]] || { echo "Unknown CI tool: $selection" >&2; exit 2; }
if [[ $mode == --one ]]; then printf '%s\n' "$destination/$selection"; fi
