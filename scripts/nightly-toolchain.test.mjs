import assert from 'node:assert/strict';
import test from 'node:test';
import * as host from '../.github/actions/resolve-rust-toolchain/select.mjs';
const module = process.argv[2];
const readPin = source => host.readPin(source, module);
const nightlyDate = channel => host.nightlyDate(channel, module);
const chooseToolchain = input => host.chooseToolchain(input, module);
const publicationTime = (channel, header, now) => host.publicationTime(channel, header, now, module);
const publication = (channel, now, request) => host.publication(channel, now, request, module);
const requireAge = (channel, now, lookup) => host.requireAge(channel, now, lookup, module);
const now = Date.parse('2026-11-22T13:00:00Z');
const pin = 'nightly-2026-11-12';
const candidate = 'nightly-2026-11-19';
const published = Date.parse('2026-11-19T13:00:00Z');

test('literal dated manifest pin and strict calendar validation', () => {
  assert.equal(readPin('# hi\n[toolchain]\nchannel = "nightly-2026-11-19" # pinned\nprofile = "minimal"\n'), candidate);
  assert.equal(readPin("[toolchain]\r\nchannel = 'nightly-2026-11-19'\r\n[other]\r\nchannel='stable'"), candidate);
  for (const value of ['nightly','stable','nightly-2026-11-31','nightly-2026-02-29','nightly-2026-11-19-extra']) {
    assert.throws(() => nightlyDate(value));
  }
  assert.throws(() => readPin('[toolchain]\nprofile = "minimal"'));
  assert.throws(() => readPin('[toolchain]\nchannel = "stable"\nchannel = "nightly"'));
});
test('routine compile and lint consume same repository pin; release exceptions are explicit', () => {
  const base = { tier: 'routine', requested: '', caller: candidate };
  assert.equal(chooseToolchain(base), candidate);
  assert.equal(chooseToolchain({...base, caller: pin}), pin);
  assert.equal(chooseToolchain({...base, caller: 'nightly-2026-11-20'}),'nightly-2026-11-20');
  assert.throws(() => chooseToolchain({...base, caller: null}), /requires a root/);
  assert.throws(() => chooseToolchain({...base, tier: 'release', caller: null}), /requires/);
  assert.throws(() => chooseToolchain({...base, caller: 'stable'}));
  assert.throws(() => chooseToolchain({...base, requested: pin}));
  assert.equal(chooseToolchain({...base, tier: 'release', requested: '1.100.0'}), '1.100.0');
});
test('quarantine is 72 elapsed hours, not three calendar dates', async () => {
  assert.equal(await requireAge(candidate, now, async () => published), published);
  await assert.rejects(requireAge(candidate, now, async () => published + 1), /72-hour/);
  await assert.rejects(requireAge(candidate, now, async () => null), /unavailable/);
  await assert.rejects(requireAge(candidate, now, async () => published - 86400000), /timestamp/);
  for (const header of [null, 'invalid', 'Fri, 19 Nov 2026 13:00:00 GMT', 'Wed, 18 Nov 2026 23:59:59 GMT', 'Mon, 23 Nov 2026 00:00:00 GMT']) {
    assert.throws(() => publicationTime(candidate, header, now));
  }
});
test('manifest HTTP errors and missing header fail closed', async () => {
  assert.equal(await publication(candidate, now, async () => new Response(null, {status: 404})), null);
  await assert.rejects(publication(candidate, now, async () => new Response(null, {status: 500})), /HTTP 500/);
  await assert.rejects(publication(candidate, now, async () => new Response(null, {status: 200})), /timestamp/);
});
