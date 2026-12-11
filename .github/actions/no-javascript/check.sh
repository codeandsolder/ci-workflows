#!/usr/bin/env bash
# Reject tracked JavaScript and TypeScript source files, including test tools.
set -euo pipefail

if [[ $# != 1 ]]; then
    printf 'Usage: %s REPOSITORY_ROOT\n' "$0" >&2
    exit 2
fi

# Read the index, not the worktree: generated/untracked artifacts are not
# source, and sparse or temporarily missing tracked files cannot escape.
# NUL delimiters and Git's case-insensitive glob pathspecs preserve every
# valid tracked path, including unusual filenames and root-level dotfiles.
git -C "$1" ls-files --cached --deduplicate -z -- \
    ':(top,icase,glob)**/*.js' ':(top,icase,glob)**/*.mjs' \
    ':(top,icase,glob)**/*.cjs' ':(top,icase,glob)**/*.jsx' \
    ':(top,icase,glob)**/*.ts' ':(top,icase,glob)**/*.mts' \
    ':(top,icase,glob)**/*.cts' ':(top,icase,glob)**/*.tsx' |
    {
        count=0
        while IFS= read -r -d '' path; do
            printf 'Prohibited JavaScript/TypeScript source: %q\n' "$path" >&2
            count=$((count + 1))
        done
        if (( count > 0 )); then
            printf 'JavaScript/TypeScript policy failed: %d tracked file(s). Remove or migrate them.\n' "$count" >&2
            exit 1
        fi
    }
printf 'JavaScript/TypeScript policy passed: no tracked source files.\n'
