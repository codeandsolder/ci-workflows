# Evaluate the actual JSON configuration, without a JS runtime.
def require($ok; $message): if $ok then . else error($message) end;
def unique_rule($rules; $slug):
    [$rules[] | select(.groupSlug == $slug)] |
    if length == 1 then .[0] else error("Expected one rule: " + $slug) end;
def regex_body: .[1:-1];

$fleet[0] as $f | $trust[0] as $t | $self[0] as $s | $upstream[0] as $u |
"github>codeandsolder/ci-workflows:renovate-ci-trust-root" as $first_party |
$f.packageRules as $rules |
$rules[-3] as $no_age | $rules[-2] as $external | $rules[-1] as $nightly |
($t.packageRules | map(select((.matchPackageNames // [] | join("")) | contains("ci-workflows"))) | .[0]) as $first_rule |
{
    "btls-fast":"btls-git-family",
    "wreq-exp":"wreq-git-family",
    "quiescence":"quiescence-git-family",
    "quiche-fast":"quiche-git-family",
    "hayro":"hayro-git-family",
    "ngspice-rs-preprocess":"spice-preprocess-git-family"
} as $git_groups |
null |
require(($f.extends | index($first_party)) != null and $s.extends == ["github>codeandsolder/ci-workflows:renovate-fleet"]; "fleet trust-root inheritance") |
require($f.automerge == true and $f.automergeType == "pr" and $f.platformAutomerge == false; "CI-gated fleet automerge") |
require($s.packageRules[0] | .matchManagers == ["github-actions","custom.regex"] and .groupSlug == "published-strict-policy" and .automerge == true and .enabled != false; "strict-policy pin group") |
require($s.packageRules[1] == {
    description:"Keep all provider self-pins on the manually advanced ci-for-ci branch in one CI-gated Renovate PR.",
    matchManagers:["github-actions"],
    matchPackageNames:["/^codeandsolder\\/ci-workflows(?:\\/|$)/"],
    matchUpdateTypes:["digest","pinDigest"],
    groupName:"Provider CI self-pins",
    groupSlug:"provider-ci-self-pins",
    automerge:true,
    automergeType:"pr"
}; "provider self-pin group") |
require($f.osvVulnerabilityAlerts == true and ($f.vulnerabilityAlerts | .automerge == true and .automergeType == "pr" and .minimumReleaseAge == null and .rangeStrategy == "update-lockfile"); "OSV fixes bypass age but not CI") |
require($f.ignoreTests == false and $t.platformAutomerge == false and $t.ignoreTests == false; "tests remain mandatory") |
require($f.minimumReleaseAge == null and $f.cargo == {minimumReleaseAgePackageManagerSync:true,minimumReleaseAgePackageManager:"3 days"} and ($f | has("minimumReleaseAgePackageManagerSync") or has("minimumReleaseAgePackageManager") or has("minimumReleaseAgeBehaviour") | not) and $f.internalChecksFilter == "strict"; "source-based registry age") |
require($f.prHourlyLimit == 1 and $f.commitHourlyLimit == 1 and $f.rebaseWhen == "auto" and $f.prConcurrentLimit == 6; "limit CI ingress") |
require($first_rule != null and ($first_rule | .automerge == true and .matchUpdateTypes == ["digest","pinDigest"] and .matchManagers == ["github-actions","custom.regex"]) and ($t.customManagers | length == 1 and .[0].datasourceTemplate == "github-digest"); "first-party digest policy") |
require($no_age | .matchPackageNames == ["/.*/"] and .minimumReleaseAge == null and .minimumReleaseAgeBuffer == null and .automerge == true and .automergeType == "pr"; "no generic age delay") |
require(all($rules[]; .automerge != false and .dependencyDashboardApproval != true); "no update-type approval or automerge exclusions") |
require($external | .matchManagers == ["cargo"] and .matchDatasources == ["crate"] and .minimumReleaseAge == "3 days" and .minimumReleaseAgeBehaviour == "timestamp-required" and (has("matchSourceUrls") or has("matchPackageNames") | not); "all registry crates quarantined regardless of declared repository") |
require(all(($rules[0:-3] + $t.packageRules)[]; has("minimumReleaseAge") | not); "age constraints only in final source rules") |
reduce ($git_groups | to_entries[]) as $entry (.;
    unique_rule($rules[0:-3]; $entry.value) as $rule |
    ($rule.matchPackageNames[0] | regex_body) as $pattern |
    require($rule | .matchManagers == ["cargo"] and .matchDatasources == ["git-refs"] and .matchUpdateTypes == ["digest"] and (has("automerge") or has("enabled") | not); "same-source Git group " + $entry.key) |
    require(all(["", ".git"][]; ("https://github.com/codeandsolder/" + $entry.key + .) | test($pattern)); "Git URL forms " + $entry.key) |
    require(("https://github.com/another-owner/" + $entry.key + ".git" | test($pattern) | not); "no other-owner grouping") |
    require(all(($git_groups | keys[]) | select(. != $entry.key); ("https://github.com/codeandsolder/" + . + ".git") | test($pattern) | not); "no cross-source grouping")
) |
unique_rule($rules[0:-3]; "routine-stable-cargo") as $stable |
require($stable | .matchManagers == ["cargo"] and .matchUpdateTypes == ["minor","patch"] and .matchCurrentVersion == "!/^0\\./" and (has("automerge") | not); "routine stable Cargo group") |
unique_rule($rules[0:-3]; "saphyr-yaml-family") as $yaml |
require($yaml | .matchManagers == ["cargo"] and .matchDatasources == ["crate"] and .matchPackageNames == ["saphyr","saphyr-parser"] and (has("automerge") or has("enabled") | not); "YAML version family") |
require(($f.customManagers // [] | length) == 0; "no duplicate pin extractor") |
require($nightly | .groupSlug == "pinned-rust-nightly" and .matchDepNames == ["rust"] and .matchDatasources == ["rust-version"] and .matchManagers == ["rust-toolchain"] and .matchFileNames == ["/^rust-toolchain\\.toml$/"] and .allowedVersions == .matchCurrentValue; "dated compiler source") |
($nightly.matchCurrentValue | regex_body) as $nightly_pattern |
require("nightly-2026-11-19" | test($nightly_pattern); "valid dated nightly") |
require(all(["stable","nightly","1.100.0","nightly-2026-11-19-x86_64-unknown-linux-gnu"][]; test($nightly_pattern) | not); "reject ambiguous compiler pins") |
require($nightly | (has("automerge") or has("automergeType") | not) and .enabled != false and .schedule == ["* * * * 1"] and .timezone == "Etc/UTC" and .updateNotScheduled == false and .minimumReleaseAge == "4 days" and .minimumReleaseAgeBehaviour == "timestamp-required" and .ignoreUnstable == false; "nightly promotion policy") |
require($f.lockFileMaintenance.automerge == true; "lockfile maintenance automerge") |
require($u | .extends == [$first_party] and .forkProcessing == "enabled" and .automerge == true and .automergeType == "pr" and .enabledManagers == ["github-actions"] and (has("lockFileMaintenance") | not) and .rebaseWhen == "auto" and .prConcurrentLimit == 1; "upstream fork scope") |
require($u.packageRules[0].matchPackageNames == ($first_rule.matchPackageNames | map("!" + .)) and $u.packageRules[0].enabled == false; "upstream fork trust exclusions") |
true
