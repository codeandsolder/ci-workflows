import { execFileSync, spawnSync } from 'node:child_process';
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import assert from 'node:assert/strict';
import test from 'node:test';
import { selectAll } from './provider-scope.mjs';

const selected = (root, event, payload, paths) => selectAll(root, event, payload, {suite: paths}).suite;

function fixture(t) {
  const root = mkdtempSync(join(tmpdir(), 'provider-scope-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const git = (...args) => execFileSync('git', ['-C', root, ...args], { encoding: 'utf8' }).trim();
  const write = (path, text) => {
    mkdirSync(join(root, path, '..'), { recursive: true });
    writeFileSync(join(root, path), text);
  };
  const commit = message => {
    git('add', '-A');
    git('commit', '-qm', message);
    return git('rev-parse', 'HEAD');
  };
  git('init', '-qb', 'main');
  git('config', 'user.name', 'Provider scope fixture');
  git('config', 'user.email', 'fixture@example.invalid');
  git('config', 'commit.gpgsign', 'false');
  write('src/nested/code.rs', 'old\n');
  write('README.md', 'original\n');
  const base = commit('initial');
  return { root, git, write, commit, base };
}

test('positive path glob selection, root and nested globstars, and rename detection', t => {
  const { root, git, write, commit, base } = fixture(t);
  const scope = ['src/**', '**/*.java', 'policy-wasm/Cargo.*'];
  write('README.md', 'doc only\n');
  const doc = commit('docs');
  assert.equal(selected(root, 'push', { before: base }, scope), false);
  write('Root.java', 'class Root {}\n');
  const java = commit('root Java');
  assert.equal(selected(root, 'push', { before: doc }, scope), true);
  write('deep/sub/Example.java', 'class Example {}\n');
  const nested = commit('nested Java');
  assert.equal(selected(root, 'push', { before: java }, scope), true);
  write('policy-wasm/Cargo.lock', 'lock\n');
  const lock = commit('lock');
  assert.equal(selected(root, 'push', { before: nested }, scope), true);
  git('mv', 'src/nested/code.rs', 'retired.rs');
  commit('move code outside selected scope');
  assert.equal(selected(root, 'push', { before: lock }, scope), true);
});

test('PR uses actual merge base, not stale event payload or unrelated main changes', t => {
  const { root, git, write, commit, base } = fixture(t);
  git('switch', '-qc', 'feature');
  write('README.md', 'PR docs\n');
  commit('docs');
  git('switch', '-q', 'main');
  write('src/nested/code.rs', 'new main\n');
  const main = commit('advance main');
  git('merge', '-q', '--no-ff', 'feature', '-m', 'test merge');
  assert.equal(selected(root, 'pull_request', { pull_request: { base: { sha: base } } }, ['src/**']), false);
  assert.equal(selected(root, 'merge_group', { merge_group: { base_sha: main } }, ['src/**']), false);
  assert.equal(selected(root, 'merge_group', { merge_group: { base_sha: base } }, ['src/**']), true);
});

test('missing history, non-merge PR, dispatch, and unsupported events require work', t => {
  const { root, base } = fixture(t);
  const paths = ['absent/**'];
  assert.equal(selected(root, 'push', { before: base }, paths), false);
  for (const before of [undefined, 'not-a-commit', '0'.repeat(40)]) {
    assert.equal(selected(root, 'push', { before }, paths), true);
  }
  assert.equal(selected(root, 'pull_request', {}, paths), true);
  assert.equal(selected(root, 'merge_group', {}, paths), true);
  assert.equal(selected(root, 'workflow_dispatch', {}, paths), true);
  assert.equal(selected(root, 'unknown', {}, paths), true);
  assert.equal(selected(join(root, 'missing'), 'push', { before: base }, paths), true);
  assert.throws(() => selected(root, 'push', { before: base }, []));
  assert.throws(() => selected(root, 'push', { before: base }, ['!src/**']));
});

test('changing gate or classifier forces all scoped validations', t => {
  const { root, write, commit, base } = fixture(t);
  write('.github/actions/merge-gate/evaluate.mjs', 'changed\n');
  commit('gate change');
  const scopes = JSON.parse(readFileSync(new URL('../provider-validation-scopes.json', import.meta.url), 'utf8'));
  for (const [name, paths] of Object.entries(scopes)) {
    assert.equal(selected(root, 'push', { before: base }, paths), true, name);
  }
});

test('all suites are independently selected for one immutable revision', t => {
  const { root, write, commit, base } = fixture(t);
  write('src/nested/code.rs', 'new\n');
  commit('source change');
  const scopes = { code: ['src/**'], docs: ['README.md'] };
  assert.deepEqual(selectAll(root, 'push', {before: base}, scopes), {code: true, docs: false});
  assert.deepEqual(selectAll(root, 'push', {}, scopes), {code: true, docs: true});
});
test('provider smoke selection includes shared runtime and policy dependencies', t => {
  const { root, write, commit, base } = fixture(t);
  const scopes = JSON.parse(readFileSync(new URL('../provider-validation-scopes.json', import.meta.url), 'utf8'));
  const cases = [
    ['.github/actions/native-packages/prepare.sh', ['sccache-smoke', 'rust-test-impact-smoke']],
    ['.github/actions/rust-strict-suites/run.mjs', ['sccache-smoke', 'rust-test-impact-smoke', 'portable-policy']],
    ['.github/actions/setup-sccache/action.yml', ['sccache-smoke', 'rust-test-impact-smoke', 'portable-policy', 'provider-checks']],
    ['policy-wasm/module.wasm.gz', ['clone-regression-smoke', 'portable-policy']],
    ['policy-wasm/src/cache.rs', ['sccache-smoke', 'rust-test-impact-smoke']],
    ['rust-toolchain.toml', ['source-quality-smoke', 'sccache-smoke', 'rust-test-impact-smoke', 'portable-policy']],
    ['.github/workflows/workflow-concurrency.yml', ['portable-policy']],
  ];
  let previous = base;
  for (const [path, names] of cases) {
    write(path, 'changed\n');
    const head = commit(path);
    for (const name of names) assert.equal(selected(root, 'push', {before: previous}, scopes[name]), true, `${name}: ${path}`);
    previous = head;
  }
});

test('unrelated native policy tests do not allocate distributed or language integration runners', t => {
  const {root, write, commit, base} = fixture(t);
  write('policy-wasm/tests/native/clones.rs', 'new fixture');
  commit('ordinary policy fixture');
  const scopes = JSON.parse(readFileSync(new URL('../provider-validation-scopes.json', import.meta.url), 'utf8'));
  const actual = selectAll(root, 'push', {before: base}, scopes);
  assert.equal(actual['portable-policy'], true);
  assert.equal(actual['clone-regression-smoke'], true);
  for (const name of ['sccache-smoke', 'rust-test-impact-smoke', 'source-quality-smoke', 'zipp-python']) {
    assert.equal(actual[name], false, name);
  }
});

const changedValidation = fileURLToPath(new URL('./changed-validation.mjs', import.meta.url));
const qualifyCommand = 'printf "QUALIFIED\\n"';

const operations = (paths, command) => JSON.stringify([{name: "test", paths, command}]);

function validation(root, args, expected, status = 0) {
  const result = spawnSync(process.execPath, [changedValidation, ...args], { cwd: root, encoding: 'utf8' });
  assert.equal(result.status, status, result.stdout + result.stderr);
  assert.equal(result.stdout.split('\n').includes('QUALIFIED'), expected, result.stdout + result.stderr);
  return result;
}

test('path-scoped command uses exact trees, literal files and directories', t => {
  const { root, git, write, commit, base } = fixture(t);
  const scope = ['src', 'literal*name'];
  write('README.md', 'doc only\n');
  const docs = commit('docs');
  validation(root, ['commits', base, docs, operations(scope, qualifyCommand)], false);
  write('literalXname', 'not a glob match\n');
  const unrelated = commit('unrelated');
  validation(root, ['commits', base, unrelated, operations(scope, qualifyCommand)], false);
  write('literal*name', 'literal filename\n');
  const literal = commit('literal');
  validation(root, ['commits', unrelated, literal, operations(scope, qualifyCommand)], true);
  write('README.md', 'another unrelated commit\n');
  const later = commit('later');
  validation(root, ['commits', unrelated, later, operations(scope, qualifyCommand)], true);
  validation(root, ['commits', literal, later, operations(scope, qualifyCommand)], false);
  git('mv', 'src/nested/code.rs', 'retired.rs');
  const moved = commit('move out of scope');
  validation(root, ['commits', later, moved, operations(scope, qualifyCommand)], true);
  git('rm', 'literal*name');
  const deleted = commit('delete scoped input');
  validation(root, ['commits', moved, deleted, operations(scope, qualifyCommand)], true);
  write('.github/workflows/check.yml', 'changed contract\n');
  const workflow = commit('workflow change');
  validation(root, ['commits', deleted, workflow, operations(scope, qualifyCommand)], true);
});

test('hosted path-scoped operation uses tested PR merge parent even in shallow checkout', t => {
  const { root, git, write, commit, base } = fixture(t);
  git('switch', '-qc', 'feature');
  write('README.md', 'PR docs\n');
  commit('docs');
  git('switch', '-q', 'main');
  write('src/nested/code.rs', 'new main\n');
  const main = commit('advance main');
  git('merge', '-q', '--no-ff', 'feature', '-m', 'test merge');
  const head = git('rev-parse', 'HEAD');
  const shallow = mkdtempSync(join(tmpdir(), 'scoped-shallow-'));
  t.after(() => rmSync(shallow, { recursive: true, force: true }));
  execFileSync('git', ['clone', '-q', '--depth=1', pathToFileURL(root).href, join(shallow, 'repo')]);
  const repo = join(shallow, 'repo');
  const eventFile = join(shallow, 'event.json');
  writeFileSync(eventFile, JSON.stringify({pull_request: {base: {sha: base}}}));
  const scope = ['src'];
  // This fetches the actual immutable first parent, not the stale event base.
  validation(repo, ['github', 'pull_request', eventFile, head, operations(scope, qualifyCommand)], false);
  writeFileSync(eventFile, JSON.stringify({merge_group: {base_sha: main}}));
  validation(repo, ['github', 'merge_group', eventFile, head, operations(scope, qualifyCommand)], false);
  writeFileSync(eventFile, JSON.stringify({before: base, ref: 'refs/heads/main'}));
  validation(repo, ['github', 'push', eventFile, head, operations(scope, qualifyCommand)], true);
  // A PR restoring the old content is still a change relative to the tested
  // parent, even if a stale API base has exactly the restored content.
  git('switch', '-qc', 'revert');
  write('src/nested/code.rs', 'old\n');
  commit('restore earlier data');
  git('switch', '-q', 'main');
  git('merge', '-q', '--no-ff', 'revert', '-m', 'merge restoration');
  writeFileSync(eventFile, JSON.stringify({pull_request: {base: {sha: base}}}));
  validation(root, ['github', 'pull_request', eventFile, git('rev-parse', 'HEAD'), operations(scope, qualifyCommand)], true);
});

test('explicit or unavailable hosted history qualifies, invalid local context fails', t => {
  const { root, base } = fixture(t);
  const eventDir = mkdtempSync(join(tmpdir(), 'scoped-event-'));
  t.after(() => rmSync(eventDir, { recursive: true, force: true }));
  const eventFile = join(eventDir, 'event.json');
  const scope = ['src'];
  for (const [event, payload] of [
    ['workflow_dispatch', {before: base}],
    ['schedule', {before: base}],
    ['unknown', {before: base}],
    ['pull_request', {pull_request: {base: {sha: base}}}],
    ['merge_group', {}],
    ['push', {before: '0'.repeat(40), ref: 'refs/heads/main'}],
    ['push', {before: base, ref: 'refs/tags/release'}],
    ['push', {before: '1'.repeat(40), ref: 'refs/heads/main'}],
  ]) {
    writeFileSync(eventFile, JSON.stringify(payload));
    validation(root, ['github', event, eventFile, base, operations(scope, qualifyCommand)], true);
  }
  validation(root, ['commits', '1'.repeat(40), base, operations(scope, qualifyCommand)], false, 2);
  validation(root, ['commits', base, '1'.repeat(40), operations(scope, qualifyCommand)], false, 2);
});

test('path-scoped validation rejects malformed contracts and propagates command failure', t => {
  const { root, write, commit, base } = fixture(t);
  write('src/nested/code.rs', 'changed\n');
  const head = commit('changed data');
  for (const paths of ['', '[]', '{}', '[""]', '["/absolute"]', '["src/../other"]', '["./src"]', '["src/"]', '["a\\u0000b"]', '[null]', 'invalid']) {
    validation(root, ['commits', base, head, paths === 'invalid' ? paths : operations(JSON.parse(paths || 'null'), qualifyCommand)], false, 2);
  }
  validation(root, ['commits', base, head, operations(['src'], '')], false, 2);
  validation(root, ['commits', base, head, operations(['src'], 'exit 7')], false, 7);
  validation(root, ['commits', base, head, operations(['src'], 'false | true')], false, 1);
});

test('multiple independent operations share one baseline without running unaffected checks', t => {
  const { root, write, commit, base } = fixture(t);
  write('src/nested/code.rs', 'changed\n');
  const head = commit('one changed input');
  const selected = [
    {name: 'docs', paths: ['README.md'], command: 'exit 91'},
    {name: 'source', paths: ['src'], command: qualifyCommand},
  ];
  validation(root, ['commits', base, head, JSON.stringify(selected)], true);
  const duplicate = [...selected, {...selected[1]}];
  validation(root, ['commits', base, head, JSON.stringify(duplicate)], false, 2);
  validation(root, ['commits', base, head, JSON.stringify([{...selected[1], typo: 1}])], false, 2);
  validation(root, ['commits', base, head, '[]'], false, 2);
});
