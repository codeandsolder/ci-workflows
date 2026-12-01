#!/usr/bin/env bash
# Run inside the standard managed compiler runtime, with the supplied SDK visible.
set -euo pipefail
sdk=$(realpath -- "${1:?usage: validate.sh SDK_ROOT SCRATCH_DIRECTORY}")
scratch=$(realpath -m -- "${2:?usage: validate.sh SDK_ROOT SCRATCH_DIRECTORY}")
mkdir -p "$scratch"
work=$(mktemp -d -- "$scratch/.musl-sdk-probe.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
cd "$work"
cat > probe.cc <<'SOURCE'
#include <cstdlib>
#include <stdexcept>
#include <string>
int main() {
    std::string value = "42";
    if (std::strtoull(value.c_str(), nullptr, 10) != 42) throw std::logic_error(value);
    return 0;
}
SOURCE
triple=x86_64-buildroot-linux-musl
flags=(--target=x86_64-linux-musl --sysroot="$sdk/$triple/sysroot" --gcc-install-dir="$sdk/lib/gcc/$triple/15.3.0")
/usr/local/libexec/sccache-client /usr/bin/clang++ "${flags[@]}" -std=c++17 -O2 -c probe.cc -o probe.o
/usr/local/libexec/sccache-client /usr/bin/clang++ "${flags[@]}" -fuse-ld=lld -static probe.o -o probe
readelf -lW probe > segments.txt
readelf -dW probe > dynamic.txt
if grep -q 'INTERP' segments.txt || grep -q '\(NEEDED\)' dynamic.txt; then
    echo 'Probe is not static' >&2
    exit 1
fi
./probe
printf 'Managed Clang/LLD static musl C++ probe passed.\n'
