import assert from 'node:assert/strict';
import test from 'node:test';
import { verifyPin } from './verify-provider-ci.mjs';
const a = 'a'.repeat(40);
const b = 'b'.repeat(40);
const c = 'c'.repeat(40);
const now = 2_000_000;
const cutoff = now - 7 * 86400;
const history = [{sha: a, time: cutoff + 1}, {sha: b, time: cutoff}, {sha: c, time: cutoff - 1}];
const approved = [a,b,c];
const workflow = (rust, gate = rust) => [
  'uses: codeandsolder/ci-workflows/.github/workflows/rust-sccache.yml@' + rust + ' # ci-for-ci',
  'uses: codeandsolder/ci-workflows/.github/workflows/merge-gate.yml@' + gate + ' # ci-for-ci',
].join('\n');

test('only an aged first-parent main revision is valid, including the exact age boundary', () => {
  assert.equal(verifyPin(workflow(b), history, approved, now), b);
  assert.throws(() => verifyPin(workflow(a), history, approved, now), /quarantine/);
  assert.throws(() => verifyPin(workflow('d'.repeat(40)), history, approved, now), /ci-for-ci/);
  assert.throws(() => verifyPin(workflow('main'), history, approved, now), /immutable/);
  assert.throws(() => verifyPin(workflow(b, c), history, approved, now), /one revision/);
  assert.throws(() => verifyPin('', history, approved, now), /No pinned/);
});

test('advancing the approval branch keeps older approved pins usable but excludes unapproved revisions', () => {
  assert.equal(verifyPin(workflow(c), history, [b,c], now), c);
  assert.throws(() => verifyPin(workflow(b), history, [c], now), /ci-for-ci/);
  assert.throws(() => verifyPin(workflow(b).replaceAll('# ci-for-ci', '# main'), history, approved, now), /track ci-for-ci/);
  assert.throws(() => verifyPin(workflow(b), [], approved, now), /first-parent/);
});
