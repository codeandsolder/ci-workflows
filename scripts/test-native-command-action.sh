#!/usr/bin/env bash
# Exercise the actual adapter with a protocol fixture, not a second cache.
set -euo pipefail
adapter=$(realpath "$(dirname -- "$0")/native-command-action.sh")
root=$(mktemp -d "${RUNNER_TEMP:-/tmp}/native-command-fixture.XXXXXXXX")
trap 'rm -rf -- "$root"' EXIT
mkdir -p "$root/checkout/space dir"
git init -q "$root/checkout"
printf '{"fixture":true}\n' >"$root/checkout/space dir/action.json"
printf '{}\n' >"$root/outside.json"
ln -s "$root/outside.json" "$root/checkout/escape.json"
cat >"$root/client" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
case "$1" in
    --capabilities) printf 'other-capability\nnative-command-action-v1\n' ;;
    --native-action) test "$#" -eq 2; cat -- "$2" ;;
    *) exit 99 ;;
esac
SH
chmod +x "$root/client"
cd "$root/checkout"
export SCCACHE_BIN="$root/client"
test "$(bash "$adapter" 'space dir/action.json' native)" = '{"fixture":true}'
for manifest in ../outside.json escape.json missing.json 'space dir'; do
    if bash "$adapter" "$manifest" native; then
        echo "Accepted invalid manifest: $manifest" >&2; exit 1
    fi
done
if bash "$adapter" 'space dir/action.json' cross; then
    echo 'Accepted unsupported execution mode' >&2; exit 1
fi
cat >"$root/client" <<'SH'
#!/usr/bin/env bash
printf 'other-capability\n'
SH
if bash "$adapter" 'space dir/action.json' native; then
    echo 'Accepted a client without native command capability' >&2; exit 1
fi
