import assert from 'node:assert/strict';
import test from 'node:test';
import { assessOutcome } from './outcome.mjs';
const base = 'a'.repeat(40), prepared = 'b'.repeat(40), generated = 'c'.repeat(40);
const ready = { OBSERVE:'success', STATUS:'ready', BASE:base, PREPARE:'success', PREPARE_CHANGED:'true', PREPARED_HEAD:prepared,
  GENERATION_REQUIRED:'false', GENERATE:'skipped', VALIDATE:'success', CHECKED:'true', RUST:'true', ELIGIBLE:'true', VALIDATED_HEAD:prepared,
  PUBLISH:'success', RELEASE:'skipped', RELEASE_NEEDED:'false' };
const state = changes => assessOutcome({...ready,...changes}).state;

test('completed candidate closes incident only after exact validated revision is published',()=>{
  assert.equal(state({}),'recovered');
  for(const changes of [{PUBLISH:'skipped'},{VALIDATED_HEAD:''},{VALIDATED_HEAD:base},{CHECKED:'false'},{PREPARE_CHANGED:'false'},{ELIGIBLE:''},{VALIDATE:'skipped'}]) {
    assert.equal(state(changes),'failed');
  }
});
test('source and dependency quarantine are pending, not failed or recovered',()=>{
  assert.equal(state({STATUS:'quarantined',PREPARE:'skipped',VALIDATE:'skipped',PUBLISH:'skipped'}),'pending');
  assert.equal(state({ELIGIBLE:'false',PUBLISH:'skipped',VALIDATED_HEAD:''}),'pending');
  assert.equal(state({GENERATION_REQUIRED:'true',GENERATE:'success',GENERATE_ELIGIBLE:'false',VALIDATE:'skipped',PUBLISH:'skipped'}),'pending');
});
test('generated artifacts must be the exact validated candidate',()=>{
  const generation = {GENERATION_REQUIRED:'true',GENERATE:'success',GENERATED_HEAD:generated,GENERATE_ELIGIBLE:'true'};
  assert.equal(state({...generation,VALIDATED_HEAD:generated}),'recovered');
  assert.equal(state(generation),'failed');
  assert.equal(state({...generation,GENERATED_HEAD:''}),'failed');
});
test('current upstream needs no publication, but an existing incident or release requires actual validation',()=>{
  const current = {STATUS:'current',PREPARE:'skipped',VALIDATED_HEAD:base,PUBLISH:'skipped'};
  assert.equal(state({...current,CHECKED:'false'}),'idle');
  assert.equal(state(current),'recovered');
  assert.equal(state({...current,RELEASE_NEEDED:'true',CHECKED:'false'}),'failed');
  assert.equal(state({...current,RELEASE_NEEDED:'true'}),'failed');
  assert.equal(state({...current,RELEASE_NEEDED:'true',RELEASE:'success'}),'recovered');
});
test('non-Rust candidate does not require Cargo eligibility, but an explicit toolchain does',()=>{
  assert.equal(state({RUST:'false',ELIGIBLE:''}),'recovered');
  assert.equal(state({RUST:'false',ELIGIBLE:'',RUST_TOOLCHAIN:'repository'}),'failed');
});
test('a failed or cancelled stage is never a green or pending outcome',()=>{
  for(const stage of ['OBSERVE','PREPARE','GENERATE','VALIDATE','PUBLISH','RELEASE']) {
    assert.equal(state({[stage]:'failure'}),'failed');
    assert.equal(state({[stage]:'cancelled'}),'failed');
  }
  assert.equal(state({STATUS:''}),'failed');
});
