import assert from 'node:assert/strict';
import test from 'node:test';
import { assess, report } from './fleet-health.mjs';
const now = Date.UTC(2026, 11, 7, 12);
const day = 86400000;
const healthy = {workflow: {state:'active'}, scheduled: {created_at:new Date(now-day).toISOString(), status:'completed', conclusion:'success'}, observation:{source:'upstream/repo:main',lastAttempt:now-day,observations:[{sha:'a'.repeat(40),firstObserved:now-day}]}};
test('a normal daily observation, including a quarantined candidate, is healthy', () => assert.deepEqual(assess(healthy, now), []));
test('disabled, missing and stale schedules are independently detectable', () => {
  assert.match(assess({...healthy, workflow:{state:'disabled_inactivity'}, scheduled:null},now).join(' '), /disabled_inactivity.*No scheduled run/);
  assert.match(assess({...healthy, scheduled:{...healthy.scheduled,created_at:new Date(now-2*day).toISOString()}},now).join(' '), /48 hours/);
});
test('failure or cancellation cannot be hidden by fresh observation metadata', () => {
  for (const conclusion of ['failure','cancelled','timed_out']) assert.deepEqual(assess({...healthy, scheduled:{...healthy.scheduled,conclusion}},now), [`Scheduled run: ${conclusion}`]);
});
test('successful scheduling does not mask missing or stale observation state', () => {
  assert.match(assess({...healthy,observation:null},now)[0],/Missing/);
  assert.match(assess({...healthy,observation:{...healthy.observation,lastAttempt:now-2*day}},now)[0],/stale/);
  assert.match(assess({...healthy,observation:{...healthy.observation,lastAttempt:now+1}},now)[0],/future/);
});
test('report identifies inventory or API failures, not healthy entries', () => {
  const r=report([{repo:'owner/ok',problems:[]},{repo:'owner/fail',url:'https://github.com/owner/fail/actions/runs/1',problems:['No scheduled run']},{repo:'owner/missing',problems:['Cannot verify tracker inventory via API']}]);
  assert.equal(r.bad.length,2); assert.match(r.markdown,/owner\/fail.*No scheduled run/); assert.match(r.markdown,/owner\/missing/); assert.doesNotMatch(r.markdown,/owner\/ok/);
});
