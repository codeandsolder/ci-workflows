#!/usr/bin/env bash
# Produce one Linux tool bundle, containing exact source provenance and licenses.
set -euo pipefail
[[ $# == 1 ]] || { echo 'usage: package.sh OUTPUT_ARCHIVE' >&2; exit 2; }
here=$(cd -- "$(dirname -- "$0")" && pwd -P)
output=$(realpath -m "$1")
[[ ! -e $output && -d $(dirname "$output") ]]
stage=$(mktemp -d "$(dirname "$output")/.ci-tool-package.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
mkdir "$stage/bin" "$stage/licenses" "$stage/sources"
"$here/build.sh" --all "$stage/bin"
identity=$("$here/build.sh" --identity)
printf '%s\n' "$identity" > "$stage/recipe-id"
printf '# CI tool bundle\n\nSource recipe: %s\n\n' "$identity" > "$stage/NOTICE.md"
# Preserve the exact corresponding source locations and upstream notices
# (including GPL ShellCheck source), instead of redistributing bare executables.
while IFS= read -r tool; do
    IFS=$'\t' read -r repo ref digest < <("$here/build.sh" --info "$tool")
    if [[ $repo == local ]]; then
        root=$(cd "$here/../.." && pwd -P)
        [[ $digest == "$(bash "$here/source-identity.sh" "$root/$ref")" ]]
        printf -- '- %s: provider-owned source %s (source SHA-256 %s; included with lockfile)\n' "$tool" "$ref" "$digest" >> "$stage/NOTICE.md"
        source_dir="$stage/sources/$tool"
        mkdir "$source_dir" "$stage/licenses/$tool"
        cp -a "$root/$ref"/{Cargo.toml,Cargo.lock,src,fixtures} "$source_dir/"
        channel=$(sed -n 's/^channel = "\(.*\)"$/\1/p' "$root/rust-toolchain.toml")
        cargo "+$channel" metadata --locked --format-version 1 --manifest-path "$root/$ref/Cargo.toml" > "$stage/local-metadata.json"
        jq '[.packages[] | select(.source != null) | {name,version,source,license,license_file,repository}]' "$stage/local-metadata.json" > "$stage/licenses/$tool/dependencies.json"
        while IFS=$'\t' read -r name version manifest license_file; do
            dependency_dir=$(dirname "$manifest")
            notices="$stage/licenses/$tool/$name-$version"
            mkdir "$notices"
            while IFS= read -r -d '' notice; do
                cp -- "$notice" "$notices/"
            done < <(find "$dependency_dir" -maxdepth 1 -type f \( -iname 'license*' -o -iname 'copying*' -o -iname 'notice*' \) -print0)
            if [[ -n $license_file ]]; then
                if [[ $license_file != /* ]]; then license_file="$dependency_dir/$license_file"; fi
                [[ -f $license_file ]]
                cp -- "$license_file" "$notices/"
            fi
        done < <(jq -r '.packages[] | select(.source != null) | [.name,.version,.manifest_path,(.license_file // "")] | @tsv' "$stage/local-metadata.json")
        rm "$stage/local-metadata.json"
        continue
    fi
    if [[ $repo == https://github.com/* ]]; then
        repo=${repo#https://github.com/}
        repo=${repo%.git}
        ref=$digest
        printf -- '- %s: https://github.com/%s/tree/%s (built from source)\n' "$tool" "$repo" "$ref" >> "$stage/NOTICE.md"
    else
        printf -- '- %s: https://github.com/%s/releases/tag/%s (binary SHA-256 %s; corresponding source https://github.com/%s/tree/%s)\n' \
            "$tool" "$repo" "$ref" "$digest" "$repo" "$ref" >> "$stage/NOTICE.md"
    fi
    mkdir "$stage/licenses/$tool"
    files=$(gh api "repos/$repo/contents?ref=$ref" --jq '.[] | select(.type=="file" and (.name|test("^(license|copying|notice)([._-].*)?$";"i"))) | .name')
    [[ -n $files ]]
    while IFS= read -r file; do
        [[ $file =~ ^[a-zA-Z0-9_.-]+$ ]]
        gh api "repos/$repo/contents/$file?ref=$ref" --jq '.content' | base64 -d > "$stage/licenses/$tool/$file"
        [[ -s "$stage/licenses/$tool/$file" ]]
    done <<< "$files"
done < <("$here/build.sh" --list)
# Exercise every executable at least once on the ABI-floor runner.
for tool in rg shellcheck shfmt oxlint actionlint doppelscan cargo-machete cross taplo typos; do
    "$stage/bin/$tool" --version >&2
done
# Verify real matching, not just successful process startup.
[[ $(printf 'alpha\nbeta\n' | "$stage/bin/rg" --no-config -x 'beta') == beta ]]
"$stage/bin/cargo-nextest" nextest --version >&2
"$stage/bin/cargo-hack" hack --version >&2
"$stage/bin/cargo-apk" apk version >&2
"$stage/bin/cargo-llvm-cov" llvm-cov --version >&2
"$stage/bin/cargo-deny" --version >&2
"$stage/bin/cargo-anoint" anoint --help >/dev/null
"$stage/bin/cargo-affected" affected --help >/dev/null
# Exercise actual parser/validator behavior in the shipped executable.
printf '{"format":1,"wgsl":["valid.wgsl"]}\n' > "$stage/wgsl-manifest.json"
"$stage/bin/wgsl-quality" "$here/wgsl/fixtures" "$stage/wgsl-manifest.json"
mkdir "$stage/wgsl-negative"
printf '@compute fn main( {\n' > "$stage/wgsl-negative/valid.wgsl"
if "$stage/bin/wgsl-quality" "$stage/wgsl-negative" "$stage/wgsl-manifest.json"; then
    echo 'Invalid shader accepted by bundled validator' >&2
    exit 1
fi
tar --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner \
    -C "$stage" -cf - recipe-id NOTICE.md licenses sources bin | gzip -n > "$output"
digest=$(sha256sum "$output" | cut -d' ' -f1)
mkdir "$stage/verified"
mapfile -t tools < <("$here/build.sh" --list)
"$here/extract.sh" "$output" "$digest" "$identity" "$stage/verified" "${tools[@]}"
for tool in "${tools[@]}"; do
    cmp "$stage/bin/$tool" "$stage/verified/$tool"
done
cmp "$stage/bin/cross-util" "$stage/verified/cross-util"
