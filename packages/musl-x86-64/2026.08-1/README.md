# x86-64 musl target SDK for managed Clang/LLD

This versioned package repackages the target portion of the exact Bootlin
2026.08-1 stable x86-64 musl SDK (GCC runtime 15.3.0, musl 1.2.6).
The resident Clang/LLD is used for compilation and linking; the package does
not include a host compiler, daemon, or compiler cache. It supplies headers,
startup objects and compatible static/dynamic C/C++ runtime libraries.

Reproduce inside a Debian build environment containing bash, GNU tar,
coreutils, curl and dpkg-deb:

```sh
./build.sh /path/to/output
```

An optional second argument is the predownloaded upstream tarball. The
script validates the exact archive SHA-256, preserves target library bytes,
and normalizes package metadata. See `SOURCE.md` for source and licensing.

To validate the resulting archive without installing it on the host:

```sh
dpkg-deb -x /path/to/output/codeandsolder-musl-x86-64-sysroot_2026.08-1_amd64.deb /path/to/scratch/extracted
sccache-runtime --project-dir /path/to/scratch --offline -- bash /path/to/recipe/validate.sh /path/to/scratch/extracted/opt/codeandsolder/x86_64-linux-musl-2026.08-1 /path/to/scratch
```

The native fleet provisions the digest-pinned Debian archive through the
existing `.sccache-runtime-packages` contract. The SDK installation root is
`/opt/codeandsolder/x86_64-linux-musl-2026.08-1`. Select `--target=x86_64-linux-musl`,
`--sysroot` at the SDK's `x86_64-buildroot-linux-musl/sysroot` and
`--gcc-install-dir` at `lib/gcc/x86_64-buildroot-linux-musl/15.3.0`.
