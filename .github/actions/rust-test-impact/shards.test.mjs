import assert from 'node:assert/strict';
import test from 'node:test';
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { archiveArgs, mergeArgs, parseAssets, phaseContext, shardArgs, shardDirectories } from './shards.mjs';

test('runtime assets must be disjoint target-relative paths', () => {
  assert.deepEqual(parseAssets('["scheduler-dashboard/pkg","fixture/data"]'), ['scheduler-dashboard/pkg','fixture/data']);
  for (const value of ['null','["../x"]','["/x"]','["a/../b"]','["a","a/b"]','["a","a"]','["-C"]','["a//b"]']) {
    assert.throws(() => parseAssets(value));
  }
});

test('producer compiles only the cargo scope; consumers share the selection without build flags', () => {
  const suite = {cargo:['--locked','--all-features'], nextest:['-E','test(example)'], continuous:true, coverage:true};
  const archive = archiveArgs(suite,'/state','/archive');
  assert.deepEqual(archive.slice(archive.indexOf('--')+1),suite.cargo);
  const shard = shardArgs(suite,'/state','/archive','/bundle',2,3);
  assert.deepEqual(shard.slice(shard.indexOf('--partition')+1),['count:2/3',...suite.nextest]);
  assert.ok(!shard.includes('--all-features'));
  const merge = mergeArgs(suite,'/state','/archive','/impact',['/first','/second']);
  assert.deepEqual(merge.slice(merge.indexOf('--')+1),suite.nextest);
  assert.equal(merge.filter(arg => arg==='--shard').length,2);
  assert.ok(!merge.includes('--partition'));
});

test('consumer reads exact producer matrix and rejects incomplete artifact inventory', () => {
  const root = mkdtempSync(join(tmpdir(),'shard-plan-'));
  const collector = {revision:'pin'};
  const env = {RUNNER_TEMP:root,TEST_PHASE:'archive',TEST_ARTIFACT_GROUP:'test',TEST_SHARD_COUNT:'2'};
  try {
    const build = phaseContext(env,collector);
    mkdirSync(build.archiveRoot);
    writeFileSync(join(build.archiveRoot,'manifest.json'),JSON.stringify({
      version:1,group:'test',collector:'pin',count:2,assets:[],suites:[{name:'unit'}],
    }));
    assert.throws(() => phaseContext({...env,TEST_PHASE:'shard',TEST_SHARD_INDEX:'3'},collector));
    const merge = phaseContext({...env,TEST_PHASE:'merge'},collector);
    mkdirSync(merge.shardsRoot);
    mkdirSync(join(merge.shardsRoot,'rust-test-shard-test-1'));
    assert.throws(() => shardDirectories(merge));
    mkdirSync(join(merge.shardsRoot,'rust-test-shard-test-2'));
    assert.equal(shardDirectories(merge).length,2);
    mkdirSync(join(merge.shardsRoot,'unexpected'));
    assert.throws(() => shardDirectories(merge));
    assert.throws(() => phaseContext({...env,TEST_PHASE:'merge'},{revision:'different'}));
  } finally { rmSync(root,{recursive:true,force:true}); }
});
