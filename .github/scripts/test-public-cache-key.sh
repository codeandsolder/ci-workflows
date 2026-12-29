#!/usr/bin/env bash
set -euo pipefail
script=$(realpath .github/actions/setup-sccache/public-cache-key.sh)
scratch=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/public-cache-key.XXXXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
cd "$scratch"
git init -q
printf '[package]\nname="fixture"\nversion="0.1.0"\n' > Cargo.toml
git add Cargo.toml
mkdir bin
# shellcheck disable=SC2016 # Literal mock program.
printf '#!/bin/sh\nprintf "%%s\\n" "$FAKE_RUSTC"\n' > bin/rustc
printf '#!/bin/sh\necho sccache fixture\n' > bin/sccache
chmod +x bin/*
export SCCACHE_PATH="$scratch/bin/sccache" PATH="$scratch/bin:$PATH"
export GITHUB_OUTPUT="$scratch/out" GITHUB_ENV="$scratch/env"
export RUNNER_OS=Linux RUNNER_ARCH=X64 ImageOS=ubuntu24 CACHE_SIZE_MIB=6144
export GITHUB_WORKFLOW=CI GITHUB_JOB=rust GITHUB_RUN_ID=111 GITHUB_RUN_ATTEMPT=1
export CACHE_SCOPE=build CACHE_RUST_TOOLCHAIN=stable CACHE_RUSTFLAGS='-D warnings'
export FAKE_RUSTC=compiler-a RUSTC=rustc
unset RUSTFLAGS CARGO_ENCODED_RUSTFLAGS CARGO_BUILD_RUSTFLAGS CARGO_BUILD_TARGET
while IFS= read -r name; do
    case "$name" in CARGO_TARGET_*_RUSTFLAGS) unset "$name";; esac
done < <(compgen -e)
key() {
    : > "$GITHUB_OUTPUT"
    : > "$GITHUB_ENV"
    bash "$script" >&2
    cat "$GITHUB_OUTPUT"
}
field() { local name=$1; awk -v key="$name" 'index($0,key "=")==1 {print substr($0,length(key)+2)}'; }
a=$(key)
[[ $a == "$(key)" ]]
restore=$(field restore-prefix <<< "$a")
workload=$(field workload-prefix <<< "$a")
graph=$(field graph-prefix <<< "$a")
base=$(field key <<< "$a")
# Every flag source affects the archive identity, independently of the
# explicit caller-provided identity. Empty globals override Cargo config too.
for name in RUSTFLAGS CARGO_ENCODED_RUSTFLAGS CARGO_BUILD_RUSTFLAGS CARGO_BUILD_TARGET CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS; do
    export "$name=-C target-feature=+simd128"
    [[ $(key | field restore-prefix) != "$restore" ]]
    unset "$name"
    [[ $a == "$(key)" ]]
done
export RUSTFLAGS=''
[[ $(key | field restore-prefix) != "$restore" ]]
unset RUSTFLAGS
export CARGO_ENCODED_RUSTFLAGS=$'-C\x1ftarget-cpu=x86-64-v2'
encoded=$(key | field restore-prefix)
CARGO_ENCODED_RUSTFLAGS='-C target-cpu=x86-64-v2'
[[ $(key | field restore-prefix) != "$encoded" ]]
unset CARGO_ENCODED_RUSTFLAGS
[[ $a == "$(key)" ]]
# Unchanged global-only configuration retains its existing archive identity.
(
    unset CACHE_RUSTFLAGS
    export RUSTFLAGS='-C target-cpu=x86-64-v2'
    digest=$(sha256sum "$SCCACHE_PATH" | cut -d' ' -f1)
    expected=$(printf '%s\0' "$RUNNER_OS" "$RUNNER_ARCH" "$ImageOS" \
        "$CACHE_RUST_TOOLCHAIN" "$FAKE_RUSTC" "$RUSTFLAGS" \
        'sccache fixture' "$digest" "$CACHE_SIZE_MIB" | git hash-object --stdin)
    [[ $(key | field restore-prefix) == "rust-sccache-v3-$expected-" ]]
)
printf '# changed executable bytes\n' >> "$SCCACHE_PATH"
[[ $(key | field restore-prefix) != "$restore" ]]
printf '#!/bin/sh\necho sccache fixture\n' > "$SCCACHE_PATH"
[[ $a == "$(key)" ]]
cat > bin/rustup <<'MOCK'
#!/bin/sh
if [ "$1" = run ] && [ "$2" = stable ] && [ "$3" = rustc ]; then printf '%s\n' "$FAKE_REQUESTED_RUSTC"; else exit 1; fi
MOCK
chmod +x bin/rustup
export FAKE_REQUESTED_RUSTC=requested-compiler
[[ $a == "$(key)" ]]
unset RUSTC
requested=$(key | field restore-prefix)
[[ $requested != "$restore" ]]
FAKE_REQUESTED_RUSTC='requested-compiler-updated'
[[ $(key | field restore-prefix) != "$requested" ]]
export RUSTC=rustc
[[ $a == "$(key)" ]]
export CACHE_EXECUTION=cross
[[ $(key | field restore-prefix) != "$restore" ]]
unset CACHE_EXECUTION
mkdir nested
git init -q nested
cp Cargo.toml nested/
git -C nested add Cargo.toml
export CACHE_REPOSITORY_PATH="$scratch/nested"
[[ $a == "$(key)" ]]
printf '\n[dependencies]\n' >> nested/Cargo.toml
git -C nested add Cargo.toml
changed=$(key | field key)
[[ $changed == "$workload"* && $changed != "$base" ]]
unset CACHE_REPOSITORY_PATH
GITHUB_RUN_ID=222
b=$(key | field key)
[[ $b != "$base" && $b == "$graph"* ]]
GITHUB_RUN_ATTEMPT=2
c=$(key | field key)
[[ $c != "$b" && $c == "$graph"* ]]
printf '\n[dependencies]\n' >> Cargo.toml
git add Cargo.toml
d=$(key | field key)
[[ $d == "$workload"* && $d != "$graph"* ]]
CACHE_SCOPE='test'
e=$(key | field key)
[[ $e == "$restore"* && $e != "$workload"* ]]
FAKE_RUSTC=compiler-b
[[ $(key | field key) != "$restore"* ]]
printf 'Generation, workload, Cargo graph, and actual compiler identities: PASS\n'
