#!/usr/bin/env node
// Administrator-run enrollment for exact, validated upstream publication.
// This is deliberately separate from Actions and never runs in candidate CI.
import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { isDeepStrictEqual } from 'node:util';
import { pathToFileURL } from 'node:url';
import { enrolled } from './fleet-health.mjs';

const publisher = 'Upstream publication';
const secret = 'UPSTREAM_PUBLISH_KEY';
const guardName = 'Upstream publication deletion guard';
const archiveName = 'Immutable upstream fork history';
const bypass = [{ actor_type: 'DeployKey', actor_id: null, bypass_mode: 'always' }];
const required = ['deletion', 'non_fast_forward', 'required_linear_history', 'pull_request', 'required_status_checks'];
const same = isDeepStrictEqual;

function check(condition, message) {
  if (!condition) throw new Error(message);
}
function api(path, method = 'GET', body) {
  const args = ['api', '--method', method, path];
  if (body !== undefined) args.push('--input', '-');
  return JSON.parse(execFileSync('gh', args, {
    encoding: 'utf8', timeout: 60_000, maxBuffer: 8 * 1024 * 1024,
    ...(body === undefined ? {} : { input: JSON.stringify(body) }),
  }));
}
function list(request, endpoint) {
  const items = [];
  for (let page = 1; ; page++) {
    const batch = request(`${endpoint}${endpoint.includes('?') ? '&' : '?'}per_page=100&page=${page}`);
    check(Array.isArray(batch), 'Unexpected GitHub list response');
    items.push(...batch);
    if (batch.length < 100) return items;
  }
}
function payload(rule) {
  const { name, target, enforcement, bypass_actors, conditions, rules } = rule;
  return { name, target, enforcement, bypass_actors, conditions, rules };
}
function guard(name, target, include, types) {
  return { name, target, enforcement: 'active', bypass_actors: [],
    conditions: { ref_name: { include: [include], exclude: [] } },
    rules: types.map(type => ({type})) };
}
function checkGuard(actual, desired) {
  check(same(payload(actual), desired), `Existing ${desired.name} differs; reconcile manually`);
}
function checkIdentity(request, root, branch) {
  const env = request(`${root}/environments/upstream-publication`);
  check(env.deployment_branch_policy?.custom_branch_policies === true &&
    env.deployment_branch_policy?.protected_branches === false,
  'Publication environment must use a custom branch policy');
  const policies = request(`${root}/environments/upstream-publication/deployment-branch-policies`);
  check(policies.total_count === 1 && policies.branch_policies?.length === 1 &&
    policies.branch_policies[0].name === branch && policies.branch_policies[0].type === 'branch',
  'Publication environment must target only the default branch');
  const keys = list(request, `${root}/keys`);
  const writers = keys.filter(key => key.read_only === false);
  const named = keys.filter(key => key.title === publisher);
  const secrets = request(`${root}/environments/upstream-publication/secrets?per_page=100`);
  check(secrets.total_count === secrets.secrets?.length, 'Incomplete publication secret inventory');
  const hasSecret = secrets.secrets.some(item => item.name === secret);
  if (!writers.length && !named.length && !hasSecret) return null;
  check(writers.length === 1 && named.length === 1 && named[0].id === writers[0].id && hasSecret,
    'Incomplete or conflicting publisher identity; expected one write key named Upstream publication and its environment secret');
  return writers[0].id;
}

// Called only by an explicitly authenticated repository administrator running
// apply. Never expose the private key in arguments, output or tracked files.
function createPublisher(repo, request) {
  const directory = mkdtempSync(join(tmpdir(), 'upstream-publication-'));
  try {
    const path = join(directory, 'publisher');
    execFileSync('ssh-keygen', ['-q', '-t', 'ed25519', '-N', '', '-C', `${publisher}: ${repo}`, '-f', path],
      {stdio: ['ignore', 'ignore', 'pipe'], timeout: 30_000});
    const created = request(`repos/${repo}/keys`, 'POST', {
      title: publisher, key: readFileSync(`${path}.pub`, 'utf8').trim(), read_only: false,
    });
    check(Number.isSafeInteger(created.id) && created.read_only === false, 'Write deploy key creation not confirmed');
    const privateKey = readFileSync(path);
    try {
      execFileSync('gh', ['secret', 'set', secret, '--repo', repo, '--env', 'upstream-publication'],
        {input: privateKey, stdio: ['pipe', 'ignore', 'pipe'], timeout: 60_000});
    } catch (error) {
      // Do not guess whether a failed API call persisted a secret. The next
      // plan rejects a partial identity. The branch bypass is still disabled.
      throw new Error('Publisher secret upload failed; inspect the key and environment secret before retrying', {cause: error});
    } finally {
      privateKey.fill(0);
    }
    return created.id;
  } finally {
    rmSync(directory, {recursive: true, force: true});
  }
}

export function provision(repo, apply = false, request = api, createIdentity = createPublisher) {
  check(/^codeandsolder\/[A-Za-z0-9_.-]+$/.test(repo) && enrolled.has(repo.split('/')[1].toLowerCase()),
    'Select an enrolled upstream-tracking repository');
  const root = `repos/${repo}`;
  const info = request(root);
  check(info.permissions?.admin === true && !info.archived && !info.disabled && info.default_branch,
    'Repository administrator authorization is required');
  const branch = info.default_branch;
  let key = checkIdentity(request, root, branch);
  const entries = list(request, `${root}/rulesets?includes_parents=true`);
  const originals = entries.filter(rule => rule.name === 'Default branch protection' && rule.source_type === 'Repository');
  check(originals.length === 1, 'Expected one repository-owned default branch ruleset');
  const original = request(`${root}/rulesets/${originals[0].id}`);
  const before = payload(original);
  check(before.enforcement === 'active' && before.target === 'branch' &&
    before.conditions?.ref_name?.include?.length === 1 &&
    ['~DEFAULT_BRANCH', `refs/heads/${branch}`].includes(before.conditions.ref_name.include[0]) &&
    before.conditions.ref_name.exclude?.length === 0 &&
    required.every(type => before.rules?.some(rule => rule.type === type)) &&
    before.rules.every(rule => required.includes(rule.type)) &&
    before.rules.find(rule => rule.type === 'required_status_checks').parameters?.strict_required_status_checks_policy === true &&
    before.rules.find(rule => rule.type === 'required_status_checks').parameters?.required_status_checks?.length > 0,
  'Unexpected default-branch protection; reconcile manually');
  check(same(before.bypass_actors, []) || same(before.bypass_actors, bypass),
    'Unexpected existing ruleset bypass');
  check(key !== null || same(before.bypass_actors, []), 'Publisher exception exists without a complete identity');
  const desired = [guard(guardName, 'branch', '~DEFAULT_BRANCH', ['deletion']),
    guard(archiveName, 'tag', 'refs/tags/fork-history/*/*', ['update', 'deletion'])];
  const existing = desired.map(rule => {
    const found = entries.filter(entry => entry.name === rule.name);
    check(found.length <= 1 && found.every(entry => entry.source_type === 'Repository'), `Ambiguous ${rule.name}`);
    if (found.length) checkGuard(request(`${root}/rulesets/${found[0].id}`), rule);
    return found[0]?.id;
  });
  const effective = () => request(`${root}/rules/branches/${encodeURIComponent(branch)}`);
  const allowed = new Set([original.id, ...existing.filter(Boolean)]);
  check(effective().every(rule => allowed.has(rule.ruleset_id)), 'Other effective branch rules require explicit reconciliation');
  if (!apply) return { repo, branch, key, original: original.id,
    needsIdentity: key === null, alreadyEnrolled: same(before.bypass_actors, bypass), guards: desired, existing };
  // Install and verify independent deletion and immutable-history rules before
  // the existing branch rule permits the repository's sole write deploy key.
  for (let i = 0; i < desired.length; i++) {
    if (!existing[i]) existing[i] = request(`${root}/rulesets`, 'POST', desired[i]).id;
    checkGuard(request(`${root}/rulesets/${existing[i]}`), desired[i]);
  }
  check(effective().some(rule => rule.ruleset_id === existing[0] && rule.type === 'deletion'),
    'Independent branch deletion protection not confirmed active');
  check(request(root).default_branch === branch && checkIdentity(request, root, branch) === key &&
    same(payload(request(`${root}/rulesets/${original.id}`)), before),
  'Publication identity or protected branch changed during enrollment');
  if (key === null) {
    key = createIdentity(repo, request);
    check(Number.isSafeInteger(key) && checkIdentity(request, root, branch) === key, 'Publisher identity creation not confirmed');
  }
  check(request(root).default_branch === branch &&
    same(payload(request(`${root}/rulesets/${original.id}`)), before), 'Protected branch or ruleset changed during provisioning');
  const after = {...before, bypass_actors: bypass};
  if (!same(before, after)) request(`${root}/rulesets/${original.id}`, 'PUT', after);
  check(same(payload(request(`${root}/rulesets/${original.id}`)), after), 'Publisher exception not confirmed');
  const rules = effective();
  check(required.every(type => rules.some(rule => rule.ruleset_id === original.id && rule.type === type)) &&
    rules.some(rule => rule.ruleset_id === existing[0] && rule.type === 'deletion'),
  'Expected effective branch rules not confirmed');
  return { repo, branch, key, original: original.id, deletionGuard: existing[0], archiveGuard: existing[1] };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    const [mode, ...repos] = process.argv.slice(2);
    check(['plan', 'apply'].includes(mode) && repos.length, 'Usage: provision.mjs plan|apply codeandsolder/REPO [...]');
    for (const repo of repos) console.log(JSON.stringify(provision(repo, mode === 'apply'), null, 2));
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
