import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, mkdirSync, rmSync, writeFileSync, symlinkSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';
import { decide } from './bridge.mjs';
import { plan, verify, request as gitRequest } from './ci-plan.mjs';

const module = resolve(process.argv[2] ?? fileURLToPath(new URL('./module.json', import.meta.url)));
const sha = 'a'.repeat(40);
const shared = (workflow) => 'codeandsolder/ci-workflows/.github/workflows/' + workflow + '.yml@' + sha;
const document = (jobs, on = 'push') => 'name: CI\non: ' + on + '\njobs:\n' + jobs;
const call = (kind) => '  ' + kind + ':\n    uses: ' + shared(kind) + '\n';

test('immutable Git source and exact execution evidence, not dirty workflow text', (t) => {
  const root = mkdtempSync(join(tmpdir(), 'ci-plan-'));
  t.after(() => rmSync(root, {recursive: true, force: true}));
  const git = (...args) => execFileSync('git', ['-C', root, ...args], {encoding: 'utf8'}).trim();
  const put = (name, value) => {
    const file = join(root, name);
    mkdirSync(dirname(file), {recursive: true});
    writeFileSync(file, value);
  };
  git('init', '-qb', 'main');
  git('config', 'user.name', 'CI test');
  git('config', 'user.email', 'ci-test@example.invalid');
  put('README.md', 'test');
  put('rust-toolchain.toml', '[toolchain]\nchannel = "nightly-2026-11-26"\n');
  git('add', '.'); git('commit', '-qm', 'base');
  const base = git('rev-parse', 'HEAD');
  put('.github/workflows/unconventional.yaml', document(call('workflow-concurrency')));
  git('add', '.'); git('commit', '-qm', 'workflow');
  const head = git('rev-parse', 'HEAD');
  put('.github/workflows/unconventional.yaml', 'invalid dirty workflow');
  const expected = plan(module, root, base, head, 'main');
  const report = {plan: expected, base, head, compiler: 'nightly-2026-11-26', results: {[expected.jobs[0].id]: true}};
  assert.deepEqual(verify(module, root, report), {verified: true});
  assert.throws(() => verify(module, root, {...report, results: {}}));
  assert.throws(() => verify(module, root, {...report, results: {[expected.jobs[0].id]: false}}));
  assert.throws(() => verify(module, root, {...report, plan: {...expected, jobs: []}}));
  assert.throws(() => verify(module, root, {...report, plan: {...expected, jobs: [{...expected.jobs[0], ref: 'd'.repeat(40)}]}}));
  assert.throws(() => verify(module, root, {...report, head: base}));
  assert.throws(() => verify(module, root, {...report, compiler: 'nightly-2026-11-23'}));
});

test('provider inputs are typed and defaulted at the exact reusable contract', () => {
  const workflow = 'on:\n  workflow_call:\n    inputs:\n      gate:\n        type: boolean\n        default: true\n      hours:\n        type: number\n        default: 72\n      command:\n        type: string\n        required: true\njobs:\n  test:\n    uses: ' + shared('rust-sccache') + '\n';
  const contract = decide('ci-contract', {workflow, inputs: {command: 'cargo test', gate: 'false'}}, module);
  assert.deepEqual(contract.inputs, {command:'cargo test', gate:false, hours:72});
  assert.equal(contract.references['codeandsolder/ci-workflows/.github/workflows/rust-sccache.yml'], sha);
  assert.throws(() => decide('ci-contract', {workflow, inputs: {command:'cargo test', gate:'off'}}, module));
  assert.throws(() => decide('ci-contract', {workflow, inputs: {command:'cargo test', unknown:'x'}}, module));
  assert.throws(() => decide('ci-contract', {workflow, inputs: {}}, module));
});

test('Git inputs reject non-UTF8 workflow bytes, non-commit baselines and symlinked compiler pins', t => {
  const root = mkdtempSync(join(tmpdir(), 'ci-plan-inputs-'));
  t.after(() => rmSync(root, {recursive:true, force:true}));
  const git = (...args) => execFileSync('git', ['-C', root, ...args], {encoding:'utf8'}).trim();
  git('init','-qb','main');
  git('config','user.name','CI test');
  git('config','user.email','ci-test@example.invalid');
  writeFileSync(join(root,'README.md'),'base');
  git('add','.'); git('commit','-qm','base');
  const base = git('rev-parse','HEAD');
  git('tag','-am','annotation','baseline',base);
  const tag = git('rev-parse','baseline');
  mkdirSync(join(root,'.github','workflows'), {recursive:true});
  const file = join(root,'.github','workflows','test.yml');
  writeFileSync(file, Buffer.from([0xff,0xfe]));
  git('add','.'); git('commit','-qm','invalid bytes');
  assert.throws(() => gitRequest(root,base,git('rev-parse','HEAD'),'main'), /UTF-8|encoded data/);
  writeFileSync(file,document(call('source-quality')));
  symlinkSync('README.md',join(root,'rust-toolchain.toml'));
  git('add','.'); git('commit','-qm','symlink');
  const head = git('rev-parse','HEAD');
  assert.throws(() => gitRequest(root,base,head,'main'), /tracked regular file/);
  assert.throws(() => gitRequest(root,tag,head,'main'), /immutable base and head commit/);
});

test('provider checkout pins belong to their exact declared paths', () => {
  const checkout = (ref, path = '.rust-skills2-gate') => '      - uses: actions/checkout@' + sha + '\n' +
    '        with:\n          repository: codeandsolder/rust-skills2\n          ref: ' + ref + '\n          path: ' + path + '\n';
  const workflow = steps => 'on: workflow_call\njobs:\n  rust:\n    runs-on: ubuntu-24.04\n    steps:\n' + steps;
  const resolve = steps => decide('ci-contract', {workflow:workflow(steps),inputs:{}}, module);
  assert.deepEqual(resolve(checkout(sha)).checkouts, {'.rust-skills2-gate': {repository:'codeandsolder/rust-skills2', revision:sha}});
  assert.throws(() => resolve(checkout('main')), /immutable revision/);
  assert.throws(() => resolve(checkout(sha,'../policy')), /invalid provider checkout path/);
  assert.throws(() => resolve(checkout(sha) + checkout('b'.repeat(40))), /conflicting provider checkout/);
});
