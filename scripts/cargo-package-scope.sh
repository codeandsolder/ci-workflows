#!/usr/bin/env bash
# Determine whether the diff intersects a package's complete local dependency
# closure. Optional, build and dev edges are all relevant. An unmapped local
# dependency or non-package path intentionally qualifies the whole scope.
set -euo pipefail
[[ $# == 3 ]] || { echo 'usage: cargo-package-scope.sh PACKAGE BASE HEAD' >&2; exit 2; }
package=$1
base=$2
head=$3
root=$(git rev-parse --show-toplevel)
cd "$root"
graph=$(cargo metadata --locked --no-deps --format-version 1 | jq -ce --arg package "$package" --arg root "$root" '
    def closure($graph; $seen; $pending):
        if ($pending | length) == 0 then {seen:$seen, unresolved:false}
        else
            $pending[0] as $path |
            if ($seen | index($path)) != null then
                closure($graph; $seen; $pending[1:])
            elif ($graph | has($path)) then
                closure($graph; $seen + [$path]; $pending[1:] + $graph[$path])
            else {seen:$seen, unresolved:true}
            end
        end;
    .packages |
    map({name, dir:(.manifest_path | sub("/Cargo.toml$"; "")),
         edges:[.dependencies[].path | select(. != null)]}) as $packages |
    ($packages | map(select(.name == $package)) |
        if length == 1 then .[0].dir else error("Expected one package: " + $package) end) as $start |
    ($packages | map({key:.dir,value:.edges}) | from_entries) as $graph |
    closure($graph; []; [$start]) as $closure |
    {all:($graph|keys), reachable:$closure.seen, unresolved:$closure.unresolved} |
    .all |= map(select(. == $root or startswith($root + "/"))) |
    .reachable |= map(select(. == $root or startswith($root + "/"))) |
    .all |= map(if . == $root then "." else ltrimstr($root + "/") end) |
    .reachable |= map(if . == $root then "." else ltrimstr($root + "/") end)
')
changes=$(git diff --no-renames --name-only -z "$base" "$head" -- | jq -Rs 'split("\u0000") | map(select(length > 0))')
jq -r --argjson graph "$graph" '
    def under($dir): $dir == "." or . == $dir or startswith($dir + "/");
    any(.[]; . as $path |
        ($graph.all | map(. as $dir | select($path | under($dir))) |
            sort_by(length) | last) as $owner |
        $graph.unresolved or $owner == null or $owner == "." or ($graph.reachable | index($owner)) != null)
' <<< "$changes"
