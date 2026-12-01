import { execFileSync } from 'node:child_process';
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import assert from 'node:assert/strict';
import test from 'node:test';
import { selected } from './provider-scope.mjs';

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

test('manifest scopes have matching unconditional workflows and explicit terminal dependencies', () => {
  const scopes = JSON.parse(readFileSync(new URL('../provider-validation-scopes.json', import.meta.url), 'utf8'));
  for (const name of Object.keys(scopes)) {
    const source = readFileSync(new URL('../workflows/' + name + '.yml', import.meta.url), 'utf8');
    assert.match(source, /^  pull_request:$/m);
    assert.match(source, /^  merge_group:$/m);
    assert.doesNotMatch(source.split(/^jobs:/m)[0], /^    paths:/m);
    assert.match(source, new RegExp('^      scope: ' + name + '$', 'm'));
    const jobs = [...source.split(/^jobs:/m)[1].matchAll(/^  ([a-z0-9-]+):$/gm)].map(match => match[1]);
    const terminal = source.split(/^  terminal:$/m)[1];
    assert.match(terminal, /if: \$\{\{ always\(\) \}\}/);
    assert.deepEqual(terminal.match(/needs: \[([^\]]+)\]/)[1].split(', '), jobs.filter(job => job !== 'terminal'));
  }
});

test('provider smoke selection includes shared runtime and policy dependencies', t => {
  const { root, write, commit, base } = fixture(t);
  const scopes = JSON.parse(readFileSync(new URL('../provider-validation-scopes.json', import.meta.url), 'utf8'));
  const cases = [
    ['.github/actions/native-packages/prepare.sh', ['sccache-smoke', 'rust-test-impact-smoke']],
    ['.github/actions/rust-strict-suites/run.mjs', ['sccache-smoke', 'rust-test-impact-smoke', 'portable-policy']],
    ['.github/actions/setup-sccache/action.yml', ['sccache-smoke', 'rust-test-impact-smoke', 'portable-policy', 'provider-checks']],
    ['policy-wasm/module.wasm.gz', ['clone-regression-smoke', 'sccache-smoke', 'rust-test-impact-smoke']],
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
