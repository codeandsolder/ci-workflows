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

test('security-only overlay preserves the aged provider and cannot alter unrelated jobs', () => {
  const overlay = 'd'.repeat(40);
  const securityPolicy = '8de5c29b43d0dca1c58ee0753911a234bf6717ca';
  const candidate = workflow(overlay, b).replace('# ci-for-ci', '# ci-for-ci-security');
  const original = 'uses: ./.ci-workflows/.github/actions/cargo-release-quarantine';
  const evidence = {
    parents: [b],
    paths: ['.github/workflows/rust-sccache.yml'],
    before: original,
    after: 'uses: codeandsolder/ci-workflows/.github/actions/cargo-release-quarantine@' + securityPolicy,
  };
  const main = [...history, {sha: securityPolicy, time: now}];
  assert.equal(verifyPin(candidate, main, approved, now, () => evidence), b);
  for (const invalid of [
    {...evidence, parents: [a]},
    {...evidence, paths: [...evidence.paths, 'Cargo.lock']},
    {...evidence, after: evidence.after + '\ncontinue-on-error: true'},
    {...evidence, after: original},
  ]) {
    assert.throws(() => verifyPin(candidate, main, approved, now, () => invalid), /only the pinned quarantine/);
  }
  assert.throws(() => verifyPin(candidate, history, approved, now, () => evidence), /only the pinned quarantine/);
  assert.throws(() => verifyPin(candidate.replace(b, a), main, approved, now, () => evidence), /quarantine/);
});
