import assert from 'node:assert/strict';
import test from 'node:test';
import { eligibleRevision, verifyPin } from './promote-provider-ci.mjs';
const a = 'a'.repeat(40);
const b = 'b'.repeat(40);
const c = 'c'.repeat(40);
const now = 2_000_000;
const cutoff = now - 7 * 86400;
const history = [{sha: a, time: cutoff + 1}, {sha: b, time: cutoff}, {sha: c, time: cutoff - 1}];
const workflow = (rust, gate = rust) => [
  'uses: codeandsolder/ci-workflows/.github/workflows/rust-sccache.yml@' + rust,
  'uses: codeandsolder/ci-workflows/.github/workflows/merge-gate.yml@' + gate,
].join('\n');

test('only an aged first-parent main revision is valid, including the exact age boundary', () => {
  assert.equal(verifyPin(workflow(b), history, now), b);
  assert.throws(() => verifyPin(workflow(a), history, now), /quarantine/);
  assert.throws(() => verifyPin(workflow('d'.repeat(40)), history, now), /first-parent/);
  assert.throws(() => verifyPin(workflow('main'), history, now), /immutable/);
  assert.throws(() => verifyPin(workflow(b, c), history, now), /one revision/);
  assert.throws(() => verifyPin('', history, now), /No pinned/);
});

test('promotion picks the newest eligible main revision, not the current tip', () => {
  assert.equal(eligibleRevision(history, now), b);
  assert.equal(eligibleRevision(history, now + 1), a);
  assert.throws(() => eligibleRevision(history, cutoff), /No provider revision/);
});
