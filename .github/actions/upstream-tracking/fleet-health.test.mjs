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


test('successful same-day no-op cannot mask the exact failed observation attempt', () => {
  const workflow = {state:'active', id:42};
  const observation = {...healthy.observation, attemptRun:{id:12345, attempt:1}};
  const scheduled = {...healthy.scheduled, id:12346, run_attempt:1};
  const attempt = {id:12345, run_attempt:1, workflow_id:42, event:'workflow_dispatch', status:'completed', conclusion:'failure'};
  assert.deepEqual(assess({workflow, observation, scheduled, attempt}, now), ['Observation attempt 12345/1: failure']);
  assert.deepEqual(assess({workflow, observation, scheduled, attempt:{...attempt, conclusion:'success'}}, now), []);
  for (const bad of [undefined, {...attempt, run_attempt:2, conclusion:'success'}, {...attempt, workflow_id:43}, {...attempt, event:'pull_request'}]) {
    assert.deepEqual(assess({workflow, observation, scheduled, attempt:bad}, now), ['Cannot verify recorded observation attempt']);
  }
});
test('same failed scheduled attempt is reported only once', () => {
  const workflow = {state:'active', id:42};
  const observation = {...healthy.observation, attemptRun:{id:12345, attempt:1}};
  const attempt = {...healthy.scheduled, id:12345, run_attempt:1, workflow_id:42, event:'schedule', conclusion:'failure'};
  assert.deepEqual(assess({workflow, observation, scheduled:attempt, attempt}, now), ['Scheduled run: failure']);
});
