#!/usr/bin/env bash
# Install the immutable upstream Wasmer CLI, not an arbitrary PATH executable.
set -euo pipefail
snapshot=false
case ${1:-} in
    --snapshot-local) : "${RUNNER_TEMP:?invocation-private snapshot directory required}"; snapshot=true ;;
    '') ;;
    *) echo "unknown Wasmer installation mode: $1" >&2; exit 2 ;;
esac
version=7.6.0
binary=wasmer
raw_digest=
release_base="https://github.com/wasmerio/wasmer/releases/download/v$version"
case "$(uname -s)/$(uname -m)" in
    Linux/x86_64) asset=wasmer-linux-amd64.tar.gz; digest=82f7efcd2af16a79498d2edde4ea1b6588440c88e7ec82560feea92f6fd5c417; raw_digest=74937d90dfa8af66ba7c67e5d8123679ed2c5c59bc77ac9e01de8757330cb2be ;;
    Linux/aarch64|Linux/arm64) asset=wasmer-linux-aarch64.tar.gz; digest=e9371a45b30661c78810119b2a130f76762b52562f5a50881d1096e6eb3f0f10 ;;
    Darwin/x86_64)
        asset=wasmer-darwin-x86_64.gz
        digest=44928887114335865e862de32dd8b441ec35bfceeea672de9c4f66027f691497
        raw_digest=d16ec7dd35da22cbdac88fd39d95879d856f4b194b2d45fee3576f0c7357ae15
        release_base="https://github.com/codeandsolder/ci-workflows/releases/download/ci-wasmer-$version-darwin-x86_64-$digest"
        ;;
    Darwin/arm64) asset=wasmer-darwin-arm64.tar.gz; digest=d3f071b3c09cf0ba847d0a734ee8da50fe37d4c97d2cea36a7230cf93cbe227a ;;
    MINGW*/x86_64|MSYS*/x86_64|CYGWIN*/x86_64)
        asset=wasmer-windows-amd64.tar.gz
        digest=0b30ee80ea6e629d4fc9160dd5fbbb40ecd1ecb964edba5d9ca07c43f591a8f5
        binary=wasmer.exe
        ;;
    *) echo 'No pinned Wasmer release for this host' >&2; exit 2 ;;
esac
# Hosted jobs use their private temporary directory; local builds reuse the
# same versioned tools directory. No dependency on a process-global PATH.
if [[ -n ${RUNNER_TEMP:-} ]]; then
    directory="$RUNNER_TEMP/wasmer-$version"
else
    directory="$HOME/tools/wasmer-$version"
fi
mkdir -p "$directory/bin"
hash() {
    if command -v sha256sum >/dev/null; then sha256sum --binary < "$1" | cut -d ' ' -f1
    else shasum -a 256 --binary < "$1" | cut -d ' ' -f1; fi
}
valid() {
    [[ -x "$directory/bin/$binary" ]] || return 1
    if [[ -n $raw_digest ]]; then
        [[ $(hash "$directory/bin/$binary") == "$raw_digest" ]]
    else
        [[ -s "$directory/verified.sha256" ]] &&
            [[ $(cat "$directory/verified.sha256") == "$digest $(hash "$directory/bin/$binary")" ]]
    fi
}
if ! valid; then
    scratch=$(mktemp -d "$directory/.install.XXXXXXXX")
    trap 'rm -rf -- "$scratch"' EXIT
    installed="${HOME:-}/tools/wasmer-$version/bin/$binary"
    if [[ $snapshot == true && -n ${HOME:-} && -n $raw_digest && -f $installed ]]; then
        # Never execute the mutable installed path. Verify the copied bytes
        # against the provider pin before even asking them for their version.
        cp -- "$installed" "$scratch/$binary"
    else
        curl --fail --location --silent --show-error --retry 3 --connect-timeout 15 --max-time 300 \
            --proto '=https' --proto-redir '=https' --output "$scratch/archive" \
            "$release_base/$asset"
        actual_digest=$(hash "$scratch/archive")
        [[ $actual_digest == "$digest" ]] || { printf 'Wasmer %s checksum mismatch: expected %s, received %s (%s bytes)\n' "$asset" "$digest" "$actual_digest" "$(wc -c < "$scratch/archive")" >&2; exit 2; }
        case "$asset" in
            *.tar.gz) tar -xzOf - "bin/$binary" < "$scratch/archive" > "$scratch/$binary" ;;
            *.gz) gzip -dc "$scratch/archive" > "$scratch/$binary" ;;
            *) exit 2 ;;
        esac
    fi
    actual_digest=$(hash "$scratch/$binary")
    if [[ -n $raw_digest ]]; then
        [[ $actual_digest == "$raw_digest" ]] || { echo 'Wasmer binary checksum mismatch' >&2; exit 2; }
    fi
    chmod 755 "$scratch/$binary"
    actual=$("$scratch/$binary" --version)
    [[ ${actual%$'\r'} == "wasmer $version" ]] || { echo "unexpected Wasmer version: $actual" >&2; exit 2; }
    printf '%s %s\n' "$digest" "$actual_digest" > "$scratch/verified.sha256"
    mv -f -- "$scratch/$binary" "$directory/bin/$binary"
    mv -f -- "$scratch/verified.sha256" "$directory/verified.sha256"
    valid
fi
printf '%s\n' "$directory/bin/$binary"
