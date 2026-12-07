import assert from 'node:assert/strict';
import test from 'node:test';
import { provision } from './provision.mjs';

const repo = 'codeandsolder/btls-fast';
const root = `repos/${repo}`;
const clone = structuredClone;
const original = {
  id: 1, source_type: 'Repository', name: 'Default branch protection', target: 'branch', enforcement: 'active', bypass_actors: [],
  conditions: { ref_name: { include: ['~DEFAULT_BRANCH'], exclude: [] } },
  rules: [{type:'deletion'}, {type:'non_fast_forward'}, {type:'required_linear_history'},
    {type:'pull_request', parameters:{allowed_merge_methods:['squash','rebase']}},
    {type:'required_status_checks', parameters:{strict_required_status_checks_policy:true,
      required_status_checks:[{context:'rust / rust',integration_id:15368}]}}],
};
function fixture(options = {}) {
  const rulesets = [clone(original)];
  const calls = [];
  let identity = !options.noIdentity;
  const request = (endpoint, method = 'GET', body) => {
    calls.push({endpoint, method, body:clone(body)});
    if (endpoint === root) return {permissions:{admin: !options.noAdmin}, default_branch:'main'};
    if (endpoint === `${root}/environments/upstream-publication`) return {deployment_branch_policy:{custom_branch_policies:true,protected_branches:false}};
    if (endpoint.endsWith('/deployment-branch-policies')) return {total_count:1,branch_policies:[{name:options.wrongBranch?'other':'main',type:'branch'}]};
    if (endpoint.startsWith(`${root}/keys?`)) return [...(identity?[{id:12,title:'Upstream publication',read_only:false}]:[]),
      {id:13,title:'Read only',read_only:true}, ...(options.otherWriter?[{id:14,title:'Other',read_only:false}]:[])];
    if (endpoint.includes('/environments/upstream-publication/secrets?')) return options.missingSecret||!identity?{total_count:0,secrets:[]}:{total_count:1,secrets:[{name:'UPSTREAM_PUBLISH_KEY'}]};
    if (endpoint.startsWith(`${root}/rulesets?`)) return rulesets.map(({id,name,source_type})=>({id,name,source_type}));
    if (endpoint === `${root}/rulesets` && method === 'POST') {
      const created = {...body,id:rulesets.length+1,source_type:'Repository'};
      rulesets.push(created);
      return clone(created);
    }
    if (endpoint.startsWith(`${root}/rulesets/`)) {
      const id = Number(endpoint.split('/').at(-1));
      const index = rulesets.findIndex(rule=>rule.id===id);
      assert(index>=0);
      if (method === 'PUT') rulesets[index] = {...body,id,source_type:'Repository'};
      return clone(rulesets[index]);
    }
    if (endpoint === `${root}/rules/branches/main`) return rulesets.filter(rule=>rule.target==='branch' && (!options.guardInactive||rule.id===1)).flatMap(rule=>rule.rules.map(item=>({...item,ruleset_id:rule.id})));
    throw new Error(`Unexpected request: ${endpoint}`);
  };
  const createIdentity = name => {assert.equal(name,repo); calls.push({method:'CREATE_IDENTITY'}); identity=true; return 12;};
  return {request,calls,rulesets,createIdentity};
}
const mutations = fixture => fixture.calls.filter(call=>call.method!=='GET');

test('plan verifies admin, one write key, environment and current protections without writing',()=>{
  const f=fixture();
  const plan=provision(repo,false,f.request);
  assert.equal(plan.key,12);
  assert.equal(plan.alreadyEnrolled,false);
  assert.deepEqual(mutations(f),[]);
});
test('apply retains all branch protection for normal writers and installs non-bypassable history guards before enabling publisher',()=>{
  const f=fixture();
  provision(repo,true,f.request);
  const writes=mutations(f);
  assert.deepEqual(writes.map(item=>item.method),['POST','POST','PUT']);
  assert.deepEqual(f.rulesets[0].rules,original.rules);
  assert.deepEqual(f.rulesets[0].conditions,original.conditions);
  assert.deepEqual(f.rulesets[0].bypass_actors,[{actor_type:'DeployKey',actor_id:null,bypass_mode:'always'}]);
  assert.deepEqual(f.rulesets[1].rules,[{type:'deletion'}]);
  assert.deepEqual(f.rulesets[2].rules,[{type:'update'},{type:'deletion'}]);
  assert.deepEqual(f.rulesets[2].conditions.ref_name.include,['refs/tags/fork-history/*/*']);
  assert(f.rulesets.slice(1).every(rule=>rule.bypass_actors.length===0));
  f.calls.length=0;
  provision(repo,true,f.request);
  assert.deepEqual(mutations(f),[]);
});
test('wrong administrator, branch, missing secret and additional writer prevent all mutations',()=>{
  for(const options of [{noAdmin:true},{wrongBranch:true},{missingSecret:true},{otherWriter:true}]) {
    const f=fixture(options);
    assert.throws(()=>provision(repo,true,f.request));
    assert.deepEqual(mutations(f),[]);
  }
});
test('unconfirmed independent deletion protection blocks bypass',()=>{
  const f=fixture({guardInactive:true});
  assert.throws(()=>provision(repo,true,f.request),/not confirmed active/);
  assert.deepEqual(f.rulesets[0],original);
});
test('unrelated repositories cannot be modified',()=>{
  const f=fixture();
  assert.throws(()=>provision('codeandsolder/ci-workflows',true,f.request));
  assert.deepEqual(f.calls,[]);
});


test('new identity is created only after both guards and before the publisher exception',()=>{
  const f=fixture({noIdentity:true});
  assert.equal(provision(repo,false,f.request).needsIdentity,true);
  assert.deepEqual(mutations(f),[]);
  provision(repo,true,f.request,f.createIdentity);
  assert.deepEqual(mutations(f).map(call=>call.method),['POST','POST','CREATE_IDENTITY','PUT']);
});
test('failed identity creation never applies publisher exception',()=>{
  const f=fixture({noIdentity:true});
  assert.throws(()=>provision(repo,true,f.request,()=>{throw new Error('upload failed');}),/upload failed/);
  assert.deepEqual(f.rulesets[0],original);
});
