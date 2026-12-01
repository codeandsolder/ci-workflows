import assert from 'node:assert/strict';
import test from 'node:test';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { extractTimings, parseTimings, prepareTimings, timingScopeKey } from './timings.mjs';

const record = (binary_id, test_name, seconds) => ({ binary_id, test_name, seconds });
const suite = {name:'probe', cargo:['--locked'], nextest:[], continuous:true};

test('timing records preserve exact binary identity and reject duplicates and invalid weights', () => {
  const valid = [record('one','same',0),record('two','same',4)];
  assert.deepEqual(parseTimings(JSON.stringify(valid)),valid);
  for (const invalid of [[valid[0],valid[0]], [record('one','bad',-1)], [record('','bad',1)], [record('one','bad',null)], {}]) {
    assert.throws(() => parseTimings(JSON.stringify(invalid)));
  }
});

test('read successful terminal attempts without replacing timings with another shard filtered events', () => {
  const rows = [
    {type:'suite',event:'started',nextest:{crate:'app',test_binary:'app',kind:'lib'}},
    {type:'suite',event:'started',nextest:{crate:'app',test_binary:'fixture',kind:'test'}},
    {type:'test',event:'ok',name:'app::app$same',exec_time:9},
    {type:'test',event:'ignored',name:'app::app$same'},
    {type:'test',event:'ok',name:'app::fixture$same',exec_time:2},
    {type:'test',event:'failed',name:'app::fixture$failed',exec_time:4},
    {type:'test',event:'ok',name:'app::fixture$untimed'},
  ];
  assert.deepEqual(extractTimings(rows.map(row=>JSON.stringify(row)).join('\n')), [
    record('app','same',9),record('app::fixture','same',2),
  ]);
});

test('history identity excludes seed paths and collector revisions but distinguishes scopes and flags', () => {
  const entry = {suite,workspace:''};
  const key = timingScopeKey([entry],['linux','x64']);
  assert.deepEqual(key,timingScopeKey([{...entry,suite:{...suite,'timing-seed':'seed.json'}}],['linux','x64']));
  assert.notDeepEqual(key,timingScopeKey([{...entry,workspace:'nested'}],['linux','x64']));
  assert.notDeepEqual(key,timingScopeKey([{...entry,suite:{...suite,continuous:false}}],['linux','x64']));
  assert.notDeepEqual(key,timingScopeKey([entry],['linux','arm64']));
});

test('producer prefers compatible cache, then explicit seed, then empty advisory history', () => {
  const root = mkdtempSync(join(tmpdir(),'test-timings-'));
  const entry = {cwd:root,timing:join(root,'cache.json'),suite:{...suite,'timing-seed':'seed.json'}};
  const output = join(root,'timings.json');
  const seed = [record('app','slow',8)];
  const current = [record('app','slow',5),record('app','new',1)];
  const warnings = [];
  try {
    writeFileSync(join(root,'seed.json'),JSON.stringify(seed));
    assert.equal(prepareTimings(entry,output),1);
    assert.deepEqual(parseTimings(readFileSync(output,'utf8')),seed);
    writeFileSync(entry.timing,JSON.stringify(current));
    assert.equal(prepareTimings(entry,output),2);
    assert.deepEqual(parseTimings(readFileSync(output,'utf8')),current);
    writeFileSync(entry.timing,'invalid');
    assert.equal(prepareTimings(entry,output,message=>warnings.push(message)),1);
    assert.equal(warnings.length,1);
    assert.equal(prepareTimings({...entry,suite},output,()=>{}),0);
    assert.deepEqual(parseTimings(readFileSync(output,'utf8')),[]);
    assert.throws(()=>prepareTimings({...entry,suite:{...suite,'timing-seed':'missing.json'}},output,()=>{}));
  } finally { rmSync(root,{recursive:true,force:true}); }
});
