#!/usr/bin/env bash
# Test the actual published cache-key script with independent input changes.
set -euo pipefail
script=$(realpath "$(dirname -- "$0")/../actions/setup-sccache/public-cache-key.sh")
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
cd -- "$tmp"
git init -q
printf '[package]\nname="fixture"\nversion="0.1.0"\n' > Cargo.toml
git add Cargo.toml
mkdir bin
cat > bin/rustc <<'MOCK'
#!/bin/sh
printf '%s\n' "$FAKE_RUSTC"
MOCK
cat > bin/sccache <<'MOCK'
#!/bin/sh
echo sccache fixture
MOCK
chmod +x bin/rustc bin/sccache
# These variables are the production cache-key action's explicit input API.
export PATH="$tmp/bin:$PATH" SCCACHE_PATH="$tmp/bin/sccache"
export GITHUB_OUTPUT="$tmp/out" GITHUB_ENV="$tmp/env"
export RUNNER_OS=Linux RUNNER_ARCH=X64 ImageOS=ubuntu24 CACHE_SIZE_MIB=6144
export GITHUB_WORKFLOW=CI GITHUB_JOB=rust GITHUB_RUN_ID=111 GITHUB_RUN_ATTEMPT=1
export CACHE_SCOPE=build CACHE_RUST_TOOLCHAIN=stable CACHE_RUSTFLAGS='-D warnings'
export FAKE_RUSTC=compiler-a RUSTC=rustc
unset CACHE_EXECUTION CACHE_REPOSITORY_PATH
key() {
    : > "$GITHUB_OUTPUT"
    : > "$GITHUB_ENV"
    bash "$script"
    cat "$GITHUB_OUTPUT"
}
field() {
    local name=$1
    sed -n "s/^$name=//p" <<< "$2"
}
same() { [[ "$1" == "$2" ]] || { printf 'Expected equality: %s\n%s\n' "$1" "$2" >&2; return 1; }; }
different() { [[ "$1" != "$2" ]] || { echo "Unexpected identical cache identity: $1" >&2; return 1; }; }
prefix() { [[ "$1" == "$2"* ]] || { echo "Wrong prefix: $1 (expected $2)" >&2; return 1; }; }
not_prefix() { [[ "$1" != "$2"* ]] || { echo "Unexpected prefix: $2" >&2; return 1; }; }

a=$(key)
same "$a" "$(key)"
restore=$(field restore-prefix "$a")
workload=$(field workload-prefix "$a")
graph=$(field graph-prefix "$a")
printf '# changed executable bytes\n' >> bin/sccache
different "$restore" "$(field restore-prefix "$(key)")"
printf '#!/bin/sh\necho sccache fixture\n' > bin/sccache
same "$a" "$(key)"
cat > bin/rustup <<'MOCK'
#!/bin/sh
if [ "$1" = run ] && [ "$2" = stable ] && [ "$3" = rustc ]; then
    printf '%s\n' "$FAKE_REQUESTED_RUSTC"
else
    exit 1
fi
MOCK
chmod +x bin/rustup
export FAKE_REQUESTED_RUSTC=requested-compiler
same "$a" "$(key)"
unset RUSTC
requested=$(key)
different "$restore" "$(field restore-prefix "$requested")"
FAKE_REQUESTED_RUSTC='requested-compiler-updated'
different "$(field restore-prefix "$requested")" "$(field restore-prefix "$(key)")"
export RUSTC=rustc
same "$a" "$(key)"
export CACHE_EXECUTION=cross
different "$restore" "$(field restore-prefix "$(key)")"
unset CACHE_EXECUTION
# An independently checked-out nested repository has the same graph identity
# until its tracked manifest changes.
mkdir nested
git -C nested init -q
cp Cargo.toml nested/Cargo.toml
git -C nested add Cargo.toml
export CACHE_REPOSITORY_PATH="$tmp/nested"
same "$a" "$(key)"
printf '\n[dependencies]\n' >> nested/Cargo.toml
git -C nested add Cargo.toml
nested_changed=$(field key "$(key)")
prefix "$nested_changed" "$workload"
different "$nested_changed" "$(field key "$a")"
unset CACHE_REPOSITORY_PATH
GITHUB_RUN_ID=222
b=$(field key "$(key)")
different "$b" "$(field key "$a")"
prefix "$b" "$graph"
GITHUB_RUN_ATTEMPT=2
c=$(field key "$(key)")
different "$c" "$b"
prefix "$c" "$graph"
printf '\n[dependencies]\n' >> Cargo.toml
git add Cargo.toml
d=$(field key "$(key)")
prefix "$d" "$workload"
not_prefix "$d" "$graph"
CACHE_SCOPE='test'
e=$(field key "$(key)")
prefix "$e" "$restore"
not_prefix "$e" "$workload"
FAKE_RUSTC=compiler-b
not_prefix "$(field key "$(key)")" "$restore"
echo "Generation, workload, Cargo graph and actual compiler identities: PASS"
