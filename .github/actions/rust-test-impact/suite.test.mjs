import assert from 'node:assert/strict';
import test from 'node:test';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { parseSuites, collectArgs, affectedArgs, useAffectedBaseline, coverageArgs, checkoutChanges, suiteStateDirectory } from './suite.mjs';

test('one canonical argument list drives the full instrumented execution', () => {
  const [suite] = parseSuites(JSON.stringify([{
    name: 'integration',
    directory: 'nested workspace',
    cargo: ['--workspace', '--locked', '--all-features', '--cargo-profile', 'fast'],
    nextest: ['--profile', 'ci', '--test-threads', '1', '-E', 'test(example name)'],
    doctests: ['--workspace', '--locked', '--all-features'],
  }]));
  const args = collectArgs(suite, '/runner temporary/impact', '/runner temporary/state');
  const separator = args.indexOf('--');
  assert.deepEqual(args.slice(separator + 1), [
    '--no-fail-fast', '--message-format', 'libtest-json-plus',
    ...suite.cargo, ...suite.nextest,
  ]);
  assert.equal(args[args.indexOf('--state-dir') + 1], '/runner temporary/state');
  assert.equal(args[args.indexOf('--aggregate-profile') + 1], '/runner temporary/impact/aggregate.profdata');
  assert.equal(args[args.indexOf('--build-info-json') + 1], '/runner temporary/impact/build.json');
  assert.deepEqual(suite.doctests, ['--workspace', '--locked', '--all-features']);
});

test('coverage is optional without changing full-suite or selection semantics', () => {
  const [suite] = parseSuites('[{"name":"unit","coverage":false}]');
  assert.deepEqual(suite.cargo, ['--workspace', '--locked']);
  const args = collectArgs(suite, '/tmp/impact', '/tmp/state');
  assert.ok(args.includes('--report-json'));
  assert.ok(!args.includes('--aggregate-profile'));
  assert.ok(!args.includes('--build-info-json'));
  assert.equal(suite.doctests, null);
});

test('reject invalid configurations and flags that take ownership of execution or output', () => {
  for (const value of [
    'null', '[]', '{}', '[{"name":"a","extra":true}]',
    '[{"name":"../elsewhere"}]', '[{"name":"a","directory":"../elsewhere"}]',
    '[{"name":"a","directory":"/absolute"}]', '[{"name":"a","cargo":"--workspace"}]',
    '[{"name":"a","coverage":"yes"}]', '[{"name":"a","nextest":["--message-format=json"]}]',
    '[{"name":"a","cargo":["--target-dir","elsewhere"]}]', '[{"name":"a","nextest":["--no-run"]}]',
    '[{"name":"a"},{"name":"a"}]',
  ]) assert.throws(() => parseSuites(value), value);
});

test('multiple named scopes preserve independent build and test arguments', () => {
  const suites = parseSuites(JSON.stringify([
    { name: 'default', cargo: ['--locked', '--lib'], nextest: ['--test-threads', '4'] },
    { name: 'dist', cargo: ['--locked', '--no-default-features', '--features=dist-server'], nextest: ['--run-ignored', 'all'] },
  ]));
  assert.deepEqual(suites.map(suite => suite.name), ['default', 'dist']);
  assert.ok(collectArgs(suites[0], '/tmp/impact/a', '/tmp/state/a').includes('--lib'));
  assert.ok(collectArgs(suites[1], '/tmp/impact/b', '/tmp/state/b').includes('--features=dist-server'));
});

test('coverage report uses exact objects and relocated source identities', () => {
  const info = {
    'coverage-objects': ['/objects/first', '/objects/second'],
    'coverage-git-root': '/producer',
    'coverage-workspace-root': '/producer/nested',
    'canonical-coverage-workspace-root': '/build',
  };
  const args = coverageArgs(info, '/consumer/nested', '/consumer', '/profile');
  assert.equal(args[0], '--instr-profile=/profile');
  assert.ok(args.includes('--path-equivalence=/producer/nested,/consumer/nested'));
  assert.ok(args.includes('--path-equivalence=/producer,/consumer'));
  assert.ok(args.includes('--path-equivalence=/build,/consumer/nested'));
  assert.deepEqual(args.slice(-2), ['/objects/first', '--object=/objects/second']);
  assert.throws(() => coverageArgs({...info, 'coverage-objects':['relative']}, '/consumer/nested', '/consumer', '/profile'));
  assert.throws(() => coverageArgs({...info, 'canonical-coverage-workspace-root':'/'}, '/consumer/nested', '/consumer', '/profile'));
});

test('continuous profiling is explicit, independent of aggregate reporting and argument scope', () => {
  const [normal, continuous] = parseSuites('[{"name":"normal"},{"name":"daemon","continuous":true,"coverage":false}]');
  assert.equal(normal.continuous, false);
  assert.equal(continuous.continuous, true);
  assert.ok(!collectArgs(normal, '/tmp/impact', '/tmp/state').includes('--continuous'));
  const args = collectArgs(continuous, '/tmp/impact', '/tmp/state');
  assert.ok(args.includes('--continuous'));
  assert.ok(!args.includes('--aggregate-profile'));
  assert.ok(args.indexOf('--continuous') < args.indexOf('--'));
  assert.throws(() => parseSuites('[{"name":"bad","continuous":"true"}]'));
});

test('checkout integrity diagnostics find tracked and untracked changes from nested workspaces', () => {
  const root = mkdtempSync(join(tmpdir(), 'rust-suite-checkout-'));
  try {
    const git = (...args) => execFileSync('git', args, { cwd: root, stdio: 'pipe' });
    git('init', '-q');
    writeFileSync(join(root, '.gitignore'), '/target/\n');
    writeFileSync(join(root, 'tracked.rs'), 'original\n');
    mkdirSync(join(root, 'nested'));
    mkdirSync(join(root, 'target'));
    git('add', '.');
    git('-c', 'user.name=CI', '-c', 'user.email=ci@example.invalid', '-c', 'commit.gpgsign=false', 'commit', '-qm', 'fixture');
    const cwd = join(root, 'nested');
    writeFileSync(join(root, 'target', 'ignored.profraw'), 'ignored');
    assert.equal(checkoutChanges(cwd), '');
    writeFileSync(join(root, 'tracked.rs'), 'changed\n');
    writeFileSync(join(root, 'default.profraw'), 'leaked');
    const changes = checkoutChanges(cwd);
    assert.match(changes, / M tracked\.rs/);
    assert.match(changes, /\?\? default\.profraw/);
    assert.doesNotMatch(changes, /ignored/);
  } finally { rmSync(root, { recursive: true, force: true }); }
});

test('instrumented build paths use stable logical scope identity, not collector or baseline versions', () => {
  const root = '/runner/target';
  const unit = suiteStateDirectory(root, '', 'unit');
  assert.match(unit, /test-impact-state[/\\][a-f0-9]{24}$/);
  assert.equal(unit, suiteStateDirectory(root, '', 'unit'));
  assert.notEqual(unit, suiteStateDirectory(root, 'nested', 'unit'));
  assert.notEqual(unit, suiteStateDirectory(root, '', 'integration'));
  assert.notEqual(unit, suiteStateDirectory(root, '', 'UNIT'));
});

test('timing seeds are optional workspace-relative paths', () => {
  const [suite] = parseSuites('[{"name":"unit","timing-seed":".ci/timings.json"}]');
  assert.equal(suite['timing-seed'],'.ci/timings.json');
  for (const value of ['../other.json','/tmp/timings.json','']) {
    assert.throws(()=>parseSuites(JSON.stringify([{name:'unit','timing-seed':value}])));
  }
});

test('affected execution is explicit and refreshes missing or stale baselines', () => {
  const [suite] = parseSuites('[{"name":"selected","affected":true}]');
  assert.equal(suite.affected, true);
  assert.equal(suite.coverage, false);
  assert.throws(() => parseSuites('[{"name":"selected","affected":true,"coverage":true}]'));
  const root = mkdtempSync(join(tmpdir(), 'affected-baseline-'));
  try {
    const db = join(root, 'coverage.db');
    const now = 1760000000000;
    assert.equal(useAffectedBaseline(suite, db, {}, now), false);
    writeFileSync(db, 'fixture');
    writeFileSync(db + '.json', JSON.stringify({collectedAt: now - 1}));
    assert.equal(useAffectedBaseline(suite, db, {}, now), true);
    assert.equal(useAffectedBaseline(suite, db, {GITHUB_REF_TYPE:'tag'}, now), false);
    assert.equal(useAffectedBaseline(suite, db, {GITHUB_EVENT_NAME:'workflow_dispatch'}, now), false);
    assert.equal(useAffectedBaseline(suite, db, {}, now + 86400000), false);
    const args = affectedArgs(suite, '/impact', '/state');
    assert.deepEqual(args.slice(0, 4), ['affected','run','--state-dir','/state']);
    assert.ok(!args.includes('--aggregate-profile'));
    assert.deepEqual(args.slice(args.indexOf('--') + 1), ['--no-fail-fast','--message-format','libtest-json-plus','--workspace','--locked']);
  } finally { rmSync(root, {recursive:true,force:true}); }
});

test('pre-build target pruning is independently opt-in and never affects collection', () => {
  const [full, ordinary, pruned] = parseSuites(JSON.stringify([
    {name:'full'}, {name:'ordinary', affected:true},
    {name:'pruned', affected:true, 'prune-targets':true},
  ]));
  assert.equal(full['prune-targets'], false);
  assert.equal(ordinary['prune-targets'], false);
  assert.equal(pruned['prune-targets'], true);
  const args = affectedArgs(pruned, '/impact', '/state');
  assert.ok(args.indexOf('--prune-targets') < args.indexOf('--'));
  assert.deepEqual(args.filter(arg => arg !== '--prune-targets'), affectedArgs(ordinary, '/impact', '/state'));
  for (const suite of [full, ordinary, pruned]) assert.ok(!collectArgs(suite, '/impact', '/state').includes('--prune-targets'));
  assert.throws(() => parseSuites('[{"name":"bad","prune-targets":true}]'), /requires affected/);
  assert.throws(() => parseSuites('[{"name":"bad","affected":true,"prune-targets":"true"}]'), /must be boolean/);
});
