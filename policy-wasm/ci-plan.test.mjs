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
const request = (workflows) => ({base: 'b'.repeat(40), head: 'c'.repeat(40), branch: 'main', workflows});
const call = (kind, withInputs = '') => '  ' + kind + ':\n    uses: ' + shared(kind) + '\n' + withInputs;
const run = workflows => decide('ci-plan', request(workflows), module);

test('all branch workflows, conditions, multiline commands, anchors and needs', () => {
  const workflows = {
    '.github/workflows/main.yaml': document(
      '  test:\n    needs: policy\n    uses: ' + shared('rust-sccache') + '\n' +
      '    with:\n      command: |\n        cargo test --locked\n        cargo doc --locked\n' +
      '  policy:\n    uses: ' + shared('source-quality') + '\n    with: &options\n      shell-format: true\n' +
      '  other:\n    uses: ' + shared('source-quality') + '\n    with: *options\n' +
      '  release:\n    if: github.event_name == \'workflow_dispatch\' || (github.event_name == \'push\' && github.ref_type == \'tag\')\n    runs-on: ubuntu-latest\n    steps:\n      - run: never\n',
      '\n  push:\n    branches: [main]\n    tags: [\'v*\']'),
    '.github/workflows/custom.yml': document(call('clone-regression')),
    '.github/workflows/releases.yml': document('  publish:\n    runs-on: ubuntu-latest\n    steps:\n      - run: never\n', '\n  push:\n    tags: [\'v[0-9]+\']'),
  };
  const result = run(workflows);
  assert.deepEqual(result.jobs.map(job => job.kind), ['source-quality', 'source-quality', 'clone-regression', 'rust-sccache']);
  assert.equal(result.jobs[0].options['shell-format'], 'true');
  assert.equal(result.jobs[1].options['shell-format'], 'true');
  assert.equal(result.jobs[3].options.command, 'cargo test --locked\ncargo doc --locked\n');
  assert.deepEqual(result.jobs[3].needs, ['.github/workflows/main.yaml:policy']);
  assert.equal(Object.keys(result.skipped).length, 2);
});

test('reject unsupported active jobs, mutable references, unknown conditions and cycles', () => {
  for (const jobs of [
    '  unknown:\n    runs-on: ubuntu-latest\n    steps:\n      - run: cargo test\n',
    '  mutable:\n    uses: ' + shared('rust-sccache').replace(sha, 'main') + '\n',
    '  expression:\n    if: unknown.value\n    uses: ' + shared('source-quality') + '\n',
    '  a:\n    needs: b\n    uses: ' + shared('source-quality') + '\n  b:\n    needs: a\n    uses: ' + shared('clone-regression') + '\n',
  ]) assert.throws(() => run({'ci.yml': document(jobs)}));
  assert.throws(() => run({'ci.yml': document(call('source-quality'), '\n  push:\n    paths: [src/**]')}));
});

test('canonical merge gate consumes completed dependencies, not arbitrary expressions', () => {
  const gate = '  gate:\n    if: ${{ always() }}\n    needs: [rust, quality]\n    uses: ' + shared('merge-gate') +
    '\n    with:\n      needs-json: ${{ toJSON(needs) }}\n      expected-results: \'[["rust","success"],["quality","success"]]\'\n';
  const jobs = '  rust:\n    uses: ' + shared('rust-sccache') + '\n  quality:\n    uses: ' + shared('source-quality') + '\n';
  const result = run({'ci.yml':document(gate + jobs)});
  assert.equal(result.jobs.at(-1).kind, 'merge-gate');
  assert.deepEqual(result.jobs.at(-1).needs, ['ci.yml:rust','ci.yml:quality']);
  assert.deepEqual(JSON.parse(result.jobs.at(-1).options['needs-json']), {quality:{result:'success',outputs:{}},rust:{result:'success',outputs:{}}});
  for (const invalid of [gate.replace('always()', 'true'), gate.replace('toJSON(needs)', 'toJSON(github)'), gate.replace('[rust, quality]', '[rust, unknown]')]) {
    assert.throws(() => run({'ci.yml':document(invalid + jobs)}));
  }
});

test('branch globs are ordered and tags-only workflows are excluded', () => {
  const result = run({
    'all.yml': document(call('source-quality'), '\n  push:\n    branches: [\'**\', \'!main\', main]'),
    'excluded.yml': document(call('clone-regression'), '\n  push:\n    branches-ignore: [main]'),
  });
  assert.equal(result.jobs.length, 1);
  assert.equal(result.jobs[0].id, 'all.yml:source-quality');
  assert.equal(Object.keys(result.skipped).length, 1);
});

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

test('inline quarantine must check the same immutable push baseline and candidate', () => {
  const expression = '${{ github.event.merge_group.base_sha || (github.event.before != \'0000000000000000000000000000000000000000\' && github.event.before) || \'origin/main\' }}';
  const job = (base, checkout = '') => '  quarantine:\n    runs-on: ubuntu-24.04\n    steps:\n      - uses: actions/checkout@' + sha + '\n' +
    checkout + '      - uses: codeandsolder/ci-workflows/.github/actions/cargo-release-quarantine@' + sha + '\n        with:\n          hours: "72"\n          lockfile: auto\n' +
    (base === null ? '' : '          base-ref: ' + base + '\n');
  for (const base of ['${{ github.event.before }}', expression, 'b'.repeat(40)]) {
    assert.equal(run({'ci.yml':document(job(base))}).jobs[0].kind, 'quarantine');
  }
  for (const base of [null, 'origin/main', 'c'.repeat(40), '${{ github.event.pull_request.base.sha }}']) {
    assert.throws(() => run({'ci.yml':document(job(base))}), /quarantine base-ref/);
  }
  assert.throws(() => run({'ci.yml':document(job(expression,'        with:\n          ref: main\n'))}), /checkout override/);
  assert.throws(() => run({'ci.yml':document(call('cargo-release-quarantine'))}), /unsupported/);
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
