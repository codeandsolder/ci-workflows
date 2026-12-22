#!/usr/bin/env bash
set -euo pipefail
root=$(mktemp -d)
trap 'rm -rf -- "$root"' EXIT
mkdir "$root/bin" "$root/manifest" "$root/missing" "$root/pinned"
# An optional existing managed project exercises the deployed helper and
# offline runtime before any mocked commands are placed on PATH.
if [[ -n ${MANAGED_NATIVE_PACKAGES_TEST_PROJECT:-} ]]; then
    prepare=$(realpath .github/actions/native-packages/prepare.sh)
    (cd -- "$MANAGED_NATIVE_PACKAGES_TEST_PROJECT"; test -f .sccache-runtime-packages; bash "$prepare" managed .sccache-runtime-packages '')
fi
export TEST_LOG=$root/calls
export PATH="$root/bin:$PATH"
cat > "$root/bin/sudo" <<'MOCK'
#!/usr/bin/env bash
printf 'sudo %s\n' "$*" >> "$TEST_LOG"
MOCK
cat > "$root/bin/sccache-runtime-profile" <<'MOCK'
#!/usr/bin/env bash
set -euo pipefail
[[ $# == 4 && $1 == roots && $2 == /usr/local/bin/sccache && $3 == "$(pwd -P)" ]]
case "${TEST_ROOTS:-ok}" in
    fail) exit 69 ;;
    incomplete) printf '%s\0' "$3" ;;
    *) printf '%s\0' "$3" "$4" ;;
esac
MOCK
cat > "$root/bin/sccache-runtime" <<'MOCK'
#!/usr/bin/env bash
printf 'runtime %s\n' "$*" >> "$TEST_LOG"
[[ $2 != *missing* ]] || exit 69
MOCK
chmod +x "$root/bin/"*
printf 'poppler-utils\n  ripgrep # guard\n\npoppler-utils\n' > "$root/manifest/.sccache-runtime-packages"
: > "$TEST_LOG"
bash .github/actions/native-packages/prepare.sh hosted "$root/manifest/.sccache-runtime-packages" ''
diff -u <(printf 'sudo apt-get update\nsudo apt-get install -y --no-install-recommends -- poppler-utils ripgrep\n') "$TEST_LOG"
: > "$TEST_LOG"
bash .github/actions/native-packages/prepare.sh managed "$root/manifest/.sccache-runtime-packages" ''
diff -u <(printf 'runtime --project-dir %s --offline -- true\n' "$root/manifest") "$TEST_LOG"
: > "$TEST_LOG"
bash .github/actions/native-packages/prepare.sh managed "$root/manifest/.sccache-runtime-packages" 'host-tool'
diff -u <(printf 'runtime --project-dir %s --offline -- true\nsudo apt-get update\nsudo apt-get install -y -- host-tool\n' "$root/manifest") "$TEST_LOG"
: > "$TEST_LOG"
for mode in fail incomplete; do
    if TEST_ROOTS="$mode" bash .github/actions/native-packages/prepare.sh managed "$root/manifest/.sccache-runtime-packages" ''; then exit 1; fi
    [[ ! -s $TEST_LOG ]]
done
cp -- "$root/manifest/.sccache-runtime-packages" "$root/manifest/other-name"
if bash .github/actions/native-packages/prepare.sh managed "$root/manifest/other-name" ''; then exit 1; else [[ $? == 65 ]]; fi
[[ ! -s $TEST_LOG ]]
printf 'poppler-utils\n' > "$root/missing/.sccache-runtime-packages"
if bash .github/actions/native-packages/prepare.sh managed "$root/missing/.sccache-runtime-packages" 'host-tool'; then exit 1; else [[ $? == 69 ]]; fi
diff -u <(printf 'runtime --project-dir %s --offline -- true\n' "$root/missing") "$TEST_LOG"
: > "$TEST_LOG"
printf '%s\n' '--allow-unauthenticated' > "$root/invalid"
if bash .github/actions/native-packages/prepare.sh hosted "$root/invalid" ''; then exit 1; else [[ $? == 65 ]]; fi
[[ ! -s $TEST_LOG ]]
bash .github/actions/native-packages/prepare.sh hosted '' ''
[[ ! -s $TEST_LOG ]]
echo 'Native package preparation tests passed'
: > "$TEST_LOG"
printf 'oracle sha256:%064d https://example.com/oracle.deb\n' 7 > "$root/pinned/.sccache-runtime-packages"
bash .github/actions/native-packages/prepare.sh managed "$root/pinned/.sccache-runtime-packages" ''
diff -u <(printf 'runtime --project-dir %s --offline -- true\n' "$root/pinned") "$TEST_LOG"
: > "$TEST_LOG"
printf 'oracle sha256:%064d https://example.com/oracle.deb\noracle\n' 7 > "$root/conflict"
if bash .github/actions/native-packages/prepare.sh hosted "$root/conflict" ''; then exit 1; else [[ $? == 65 ]]; fi
[[ ! -s $TEST_LOG ]]
printf 'archive contents\n' > "$root/deb-fixture"
digest=$(sha256sum "$root/deb-fixture" | cut -d ' ' -f1)
export TEST_DEB_FIXTURE=$root/deb-fixture
cat > "$root/bin/curl" <<'MOCK'
#!/usr/bin/env bash
set -euo pipefail
retry_all=false retry_count='' timeout='' retry_limit='' connect_limit='' output='' url=''
while (($#)); do
    case "$1" in
        --retry-all-errors) retry_all=true ;;
        --retry) retry_count=$2; shift ;;
        --max-time) timeout=$2; shift ;;
        --retry-max-time) retry_limit=$2; shift ;;
        --connect-timeout) connect_limit=$2; shift ;;
        --output) output=$2; shift ;;
        https://*) url=$1 ;;
    esac
    shift
done
[[ "$retry_all" == true && "$retry_count" == 3 && "$timeout" == 300 &&
   "$retry_limit" == 300 && "$connect_limit" == 15 &&
   "$url" == https://example.com/oracle.deb && -n "$output" ]]
if [[ "${TEST_DOWNLOAD_FAIL:-false}" == true ]]; then
    # A transport failure after retries may leave a partial file.
    printf 'partial' >"$output"
    exit 22
fi
cp "$TEST_DEB_FIXTURE" "$output"
MOCK
cat > "$root/bin/dpkg-deb" <<'MOCK'
#!/usr/bin/env bash
case "$3" in Package) echo oracle;; Version) echo 47-1;; *) exit 1;; esac
MOCK
cat > "$root/bin/dpkg-query" <<'MOCK'
#!/usr/bin/env bash
printf '47-1'
MOCK
chmod +x "$root/bin/"{curl,dpkg-deb,dpkg-query}
printf 'oracle sha256:%s https://example.com/oracle.deb\nripgrep\n' "$digest" > "$root/pinned/.sccache-runtime-packages"
bash .github/actions/native-packages/prepare.sh hosted "$root/pinned/.sccache-runtime-packages" ''
[[ $(<"$TEST_LOG") == *'sudo apt-get install -y --no-install-recommends -- '*'/oracle.deb ripgrep' ]]
: > "$TEST_LOG"
printf 'oracle sha256:%064d https://example.com/oracle.deb\n' 7 > "$root/wrong-digest"
if bash .github/actions/native-packages/prepare.sh hosted "$root/wrong-digest" ''; then exit 1; fi
[[ ! -s $TEST_LOG ]]
# A failed download must never pass its partial archive to apt.
if TEST_DOWNLOAD_FAIL=true bash .github/actions/native-packages/prepare.sh hosted "$root/pinned/.sccache-runtime-packages" ''; then
    echo 'Exhausted download unexpectedly accepted' >&2
    exit 1
else
    [[ $? == 22 ]]
fi
[[ ! -s $TEST_LOG ]]
echo 'Pinned Debian archive hosted/managed tests passed'
