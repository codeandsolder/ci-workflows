#!/usr/bin/env bash
# Repackage the exact upstream target SDK; no compiler build or host install.
set -euo pipefail
recipe=$(cd -- "$(dirname -- "$0")" && pwd -P)
out=$(realpath -m -- "${1:?usage: build.sh OUTPUT_DIRECTORY [BOOTLIN_ARCHIVE]}")
mkdir -p "$out"
archive=${2:-$out/x86-64--musl--stable-2026.08-1.tar.xz}
archive=$(realpath -m -- "$archive")
if [[ ! -f $archive ]]; then
    curl --fail --location --retry 3 --output "$archive" https://toolchains.bootlin.com/downloads/releases/toolchains/x86-64/tarballs/x86-64--musl--stable-2026.08-1.tar.xz
fi
printf '%s  %s\n' 78d3a4683d6ac47b5ee73bd5bce210b55eb93dff1b137c61298af97eb0d2b5a6 "$archive" | sha256sum -c -
work=$(mktemp -d -- "$out/.musl-sdk.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
sdk=$work/x86-64--musl--stable-2026.08-1
tar -xJf "$archive" -C "$work"
name=codeandsolder-musl-x86-64-sysroot
root=$work/package
prefix=$root/opt/codeandsolder/x86_64-linux-musl-2026.08-1
triple=x86_64-buildroot-linux-musl
mkdir -p "$root/DEBIAN" "$prefix/$triple/sysroot/usr" "$prefix/lib/gcc/$triple/15.3.0" "$root/usr/share/doc/$name"
# Retain the target headers, runtime libraries and GCC startup/support objects.
# Exclude host compiler executables, debugger, compiler plugins and target OS
# configuration. The resident Clang/LLD is the only compiler/linker provider.
cp -a "$sdk/$triple/include" "$sdk/$triple/lib" "$sdk/$triple/lib64" "$prefix/$triple/"
cp -a "$sdk/$triple/sysroot/lib" "$sdk/$triple/sysroot/lib64" "$prefix/$triple/sysroot/"
cp -a "$sdk/$triple/sysroot/usr/include" "$sdk/$triple/sysroot/usr/lib" "$sdk/$triple/sysroot/usr/lib64" "$sdk/$triple/sysroot/usr/share" "$prefix/$triple/sysroot/usr/"
gcc=$sdk/lib/gcc/$triple/15.3.0
cp -a "$gcc/include" "$gcc/include-fixed" "$gcc/"*.o "$gcc/"*.a "$prefix/lib/gcc/$triple/15.3.0/"
# Remove libtool metadata with nonrelocatable upstream build paths; Clang,
# LLD, CMake and pkg-config use the actual target libraries and headers.
find "$prefix" -type f -name '*.la' -delete
cp -a "$recipe/UPSTREAM.txt" "$recipe/components.csv" "$recipe/buildroot.defconfig" "$recipe/licenses" "$root/usr/share/doc/$name/"
cp "$recipe/SOURCE.md" "$root/usr/share/doc/$name/copyright"
cat > "$root/DEBIAN/control" <<CONTROL
Package: $name
Version: 2026.08-1
Architecture: amd64
Maintainer: codeandsolder
Section: devel
Priority: optional
Description: Bootlin x86-64 musl target sysroot for Clang and LLD
 Target headers, musl 1.2.6 and GCC 15.3 runtime libraries from the
 immutable Bootlin Buildroot SDK. No host compiler or cache is included.
CONTROL
# Normalize archive metadata while preserving executable/library modes and symlinks.
find "$root" -exec touch -h -d '2026-09-06 06:59:28 UTC' {} +
SOURCE_DATE_EPOCH=$(date -u -d '2026-09-06 06:59:28 UTC' +%s) dpkg-deb --build --root-owner-group -Zxz "$root" "$out/${name}_2026.08-1_amd64.deb"
sha256sum "$out/${name}_2026.08-1_amd64.deb"
