#!/usr/bin/env node
const assert=require('node:assert/strict');
const fs=require('node:fs');
const fleet=JSON.parse(fs.readFileSync('renovate-fleet.json','utf8'));
const trust=JSON.parse(fs.readFileSync('renovate-ci-trust-root.json','utf8'));
const self=JSON.parse(fs.readFileSync('renovate.json','utf8'));
const firstParty='github>codeandsolder/ci-workflows:renovate-ci-trust-root';
const main='github>codeandsolder/ci-workflows:renovate-fleet';
assert(fleet.extends.includes(firstParty));
assert.deepEqual(self.extends,[main]);
assert.equal(fleet.automerge,true);
assert.equal(fleet.automergeType,'pr');
assert.equal(fleet.platformAutomerge,false);
const strictPolicy=self.packageRules[0];
assert.deepEqual(strictPolicy.matchManagers,['github-actions','custom.regex']);
assert.equal(strictPolicy.groupSlug,'published-strict-policy');
assert.equal(strictPolicy.automerge,true);
assert.notEqual(strictPolicy.enabled,false);
assert.deepEqual(self.packageRules[1],{
 description:'Keep all provider self-pins on the manually advanced ci-for-ci branch in one CI-gated Renovate PR.',
 matchManagers:['github-actions'],
 matchPackageNames:['/^codeandsolder\\/ci-workflows(?:\\/|$)/'],
 matchUpdateTypes:['digest','pinDigest'],
 groupName:'Provider CI self-pins',
 groupSlug:'provider-ci-self-pins',
 automerge:true,
 automergeType:'pr'
});
require('node:child_process').execFileSync(process.execPath,['scripts/promote-strict-policy.mjs'],{stdio:'inherit'});
assert.equal(fleet.osvVulnerabilityAlerts,true);
assert.equal(fleet.vulnerabilityAlerts.automerge,true);
assert.equal(fleet.vulnerabilityAlerts.automergeType,'pr');
assert.equal(fleet.vulnerabilityAlerts.minimumReleaseAge,null);
assert.equal(fleet.vulnerabilityAlerts.rangeStrategy,'update-lockfile');
assert.equal(fleet.ignoreTests,false);
assert.equal(trust.platformAutomerge,false);
assert.equal(trust.ignoreTests,false);
assert.equal(fleet.minimumReleaseAge,null, 'age scope is determined by dependency source, not consuming repository');
assert.deepEqual(fleet.cargo,{minimumReleaseAgePackageManagerSync:true,minimumReleaseAgePackageManager:"3 days"});
assert.equal(fleet.minimumReleaseAgePackageManagerSync,undefined,"scope resolver age sync to Cargo");
assert.equal(fleet.minimumReleaseAgePackageManager,undefined,"do not impose release age on other package managers");
assert.equal(Object.hasOwn(fleet,'minimumReleaseAgeBehaviour'),false);
assert.equal(fleet.internalChecksFilter,'strict');
// Limit CI-producing commits, not just PR creation. Preserve CI-gated,
// up-to-date automerge without unbounded CI ingress.
assert.equal(fleet.prHourlyLimit,1);
assert.equal(fleet.commitHourlyLimit,1);
assert.equal(fleet.rebaseWhen,'auto');
assert.equal(fleet.prConcurrentLimit,6);
const firstRule=trust.packageRules.find(r=>(r.matchPackageNames||[]).join('').includes('ci-workflows'));
assert(firstRule);
assert.equal(firstRule.automerge,true);
assert.deepEqual(firstRule.matchUpdateTypes,['digest','pinDigest']);
assert.deepEqual(firstRule.matchManagers,['github-actions','custom.regex']);
assert.equal(trust.customManagers.length,1);
assert.equal(trust.customManagers[0].datasourceTemplate,'github-digest');
const noAge=fleet.packageRules.at(-3);
assert.deepEqual(noAge.matchPackageNames,['/.*/']);
assert.equal(noAge.minimumReleaseAge,null);
assert.equal(noAge.minimumReleaseAgeBuffer,null);
assert.equal(noAge.automerge,true);
assert.equal(noAge.automergeType,'pr');
for (const rule of fleet.packageRules) {
 assert.notEqual(rule.automerge,false,'no update-type automerge exclusions');
 assert.notEqual(rule.dependencyDashboardApproval,true,'no update-type approval exclusions');
}
const externalCrates=fleet.packageRules.at(-2);
assert.deepEqual(externalCrates.matchManagers,['cargo']);
assert.deepEqual(externalCrates.matchDatasources,['crate']);
assert.equal(externalCrates.minimumReleaseAge,'3 days');
assert.equal(externalCrates.minimumReleaseAgeBehaviour,'timestamp-required');
// Crate names are not repository owner identifiers. Do not waive age for
// a crate using a self-declared repository URL. First-party Git dependencies
// and Actions have different datasources and never match this registry rule.
assert.equal(Object.hasOwn(externalCrates,'matchSourceUrls'),false);
assert.equal(Object.hasOwn(externalCrates,'matchPackageNames'),false);
for (const rule of [...fleet.packageRules.slice(0,-3),...trust.packageRules]) {
 assert.equal(Object.hasOwn(rule,'minimumReleaseAge'),false, 'age policy belongs in final source-based rules');
}
// Same-source Git updates are grouped without weakening registry age policy.
const gitGroups = {
 'btls-fast':'btls-git-family',
 'wreq-exp':'wreq-git-family',
 'quiescence':'quiescence-git-family',
 'quiche-fast':'quiche-git-family',
 'hayro':'hayro-git-family',
 'ngspice-rs-preprocess':'spice-preprocess-git-family',
};
for (const [repo, slug] of Object.entries(gitGroups)) {
 const rule=fleet.packageRules.find(r=>r.groupSlug===slug);
 assert(rule,slug);
 assert.deepEqual(rule.matchManagers,['cargo']);
 assert.deepEqual(rule.matchDatasources,['git-refs']);
 assert.deepEqual(rule.matchUpdateTypes,['digest']);
 assert.equal(rule.automerge,undefined);
 assert.equal(rule.enabled,undefined);
 assert(fleet.packageRules.indexOf(rule)<fleet.packageRules.indexOf(noAge));
 const pattern=new RegExp(rule.matchPackageNames[0].slice(1,-1));
 for (const suffix of ['', '.git']) assert(pattern.test('https://github.com/codeandsolder/'+repo+suffix));
 assert(!pattern.test('https://github.com/another-owner/'+repo+'.git'));
 for (const other of Object.keys(gitGroups).filter(r=>r!==repo)) assert(!pattern.test('https://github.com/codeandsolder/'+other+'.git'));
}
const quarantine=fs.readFileSync('.github/workflows/cargo-release-quarantine.yml','utf8');
assert(!quarantine.includes('github.repository_owner'),'do not exempt all dependencies by caller ownership');
const stable=fleet.packageRules.find(r=>r.groupSlug==='routine-stable-cargo');
assert.deepEqual(stable.matchManagers,['cargo']);
assert.deepEqual(stable.matchUpdateTypes,['minor','patch']);
assert.equal(stable.matchCurrentVersion,'!/^0\\./');
assert.equal(stable.automerge,undefined);
assert(fleet.packageRules.indexOf(stable)<fleet.packageRules.indexOf(noAge));
// The YAML loader implements the parser's version-specific event trait.
const yamlFamily=fleet.packageRules.find(r=>r.groupSlug==='saphyr-yaml-family');
assert.deepEqual(yamlFamily.matchManagers,['cargo']);
assert.deepEqual(yamlFamily.matchDatasources,['crate']);
assert.deepEqual(yamlFamily.matchPackageNames,['saphyr','saphyr-parser']);
assert.equal(yamlFamily.automerge,undefined);
assert.equal(yamlFamily.enabled,undefined);
assert(fleet.packageRules.indexOf(yamlFamily)<fleet.packageRules.indexOf(noAge));
// The native root manifest is the only compiler source. The last rule
// keeps dated-nightly scheduling and age constraints without a merge exception.
assert.equal(fleet.customManagers?.length ?? 0,0,'no duplicate workflow pin extractor');
const nightlyGroup=fleet.packageRules.at(-1);
assert.equal(nightlyGroup.groupSlug,'pinned-rust-nightly');
assert.deepEqual(nightlyGroup.matchDepNames,['rust']);
assert.deepEqual(nightlyGroup.matchDatasources,['rust-version']);
assert.deepEqual(nightlyGroup.matchManagers,['rust-toolchain']);
assert.deepEqual(nightlyGroup.matchFileNames,['/^rust-toolchain\\.toml$/']);
const nightly=new RegExp(nightlyGroup.matchCurrentValue.slice(1,-1));
assert.equal(nightlyGroup.allowedVersions,nightlyGroup.matchCurrentValue);
assert(nightly.test('nightly-2026-11-19'));
for (const value of ['stable','nightly','1.100.0','nightly-2026-11-19-x86_64-unknown-linux-gnu']) {
 assert(!nightly.test(value),value);
}
assert.equal(nightlyGroup.automerge,undefined);
assert.equal(nightlyGroup.automergeType,undefined);
assert.notEqual(nightlyGroup.enabled,false);
assert.deepEqual(nightlyGroup.schedule,['* * * * 1']);
assert.equal(nightlyGroup.timezone,'Etc/UTC');
assert.equal(nightlyGroup.updateNotScheduled,false);
assert.equal(nightlyGroup.minimumReleaseAge,'4 days');
assert.equal(nightlyGroup.minimumReleaseAgeBehaviour,'timestamp-required');
assert.equal(nightlyGroup.ignoreUnstable,false);
assert(fleet.packageRules.indexOf(nightlyGroup)>fleet.packageRules.indexOf(noAge));
assert.equal(fleet.lockFileMaintenance.automerge,true);
console.log('Shared fleet Renovate configuration and trust-root precedence invariants: PASS');

const upstreamFork=JSON.parse(fs.readFileSync('renovate-upstream-fork.json','utf8'));
assert.deepEqual(upstreamFork.extends,[firstParty]);
assert.equal(upstreamFork.forkProcessing,'enabled');
assert.equal(upstreamFork.automerge,true);
assert.equal(upstreamFork.automergeType,'pr');
assert.deepEqual(upstreamFork.enabledManagers,['github-actions']);
assert.equal(upstreamFork.lockFileMaintenance,undefined);
assert.equal(upstreamFork.rebaseWhen,'auto');
assert.equal(upstreamFork.prConcurrentLimit,1);
const [exclusion]=upstreamFork.packageRules;
assert.deepEqual(exclusion.matchPackageNames,firstRule.matchPackageNames.map(pattern=>'!'+pattern));
assert.equal(exclusion.enabled,false);
console.log('Upstream patch-fork Renovate scope: PASS');
