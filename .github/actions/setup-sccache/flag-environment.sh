#!/usr/bin/env bash
# Enumerate Cargo compiler-configuration environment without losing the
# distinction between unset and empty or the encoded flags' unit separators.
set -euo pipefail
[[ $# == 1 ]] || exit 2
mode=$1
case "$mode" in archive-extra|json) ;; *) exit 2 ;; esac
entries() {
    local name
    while IFS= read -r name; do
        case "$name" in
            RUSTFLAGS|CARGO_ENCODED_RUSTFLAGS|CARGO_BUILD_RUSTFLAGS|CARGO_BUILD_TARGET|CARGO_TARGET_*_RUSTFLAGS)
                # The archive's primary flag string already identifies a
                # nonempty global RUSTFLAGS when there is no separate override.
                # Preserve the identical semantic key for those workloads.
                if [[ $mode == archive-extra && $name == RUSTFLAGS && -n ${RUSTFLAGS:-} && -z ${CACHE_RUSTFLAGS:-} ]]; then
                    continue
                fi
                printf '%s\0%s\0' "$name" "${!name}"
                ;;
        esac
    done < <(compgen -e | LC_ALL=C sort -u)
}
case "$mode" in
    archive-extra) entries ;;
    json)
        entries | jq -Rs 'split("\u0000") | .[:-1] | [range(0;length;2) as $i | {key:.[$i],value:.[$i+1]}] | from_entries'
        ;;
esac
