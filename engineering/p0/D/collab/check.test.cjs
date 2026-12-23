'use strict';
const test=require('node:test');
const assert=require('node:assert/strict');
const {validate,compare,checkSources}=require('./check.cjs');
const [pilot]=require('./registry.json');
const examples=require('./chat.js');
const check=(patch,cases=examples)=>validate({...pilot,...patch},cases,new Set());
test('same ID can be consumed at multiple levels, but defined only once',()=>{
  check({});
  assert.throws(()=>check({},examples.concat(examples[0])),/duplicate/);
  assert.throws(()=>check({consumers:[{kind:'flow',name:'x',uses:['chat.gone']}]}),/missing case/);
  assert.throws(()=>check({consumers:[{kind:'unregistered',name:'x',uses:'*'}]}),/unknown consumer/);
});
test('a candidate can cover a single page with different effects and no provider yet',()=>{
  check({id:'settings',provider:null,consumers:[{kind:'page',name:'设置',uses:'*'}]},
    [{id:'settings.offline',name:'离线',group:'偏好',hint:'原值保留',fixture:'offline',expect:{writes:0,result:'unchanged'}}]);
});
test('no integration without public contract or matching version',()=>{
  const revision=pilot.provider.revision;
  const integration={test:'a',evidence:'b',result:'passed',revision,cases:['chat.ready']};
  const api={command:'read',types:['Reading'],doc:'contracts/API.md',compatibility:'v1',revision};
  assert.throws(()=>check({integration}));
  assert.throws(()=>check({api,integration:{...integration,apiRevision:'0'.repeat(40)}}),/different API/);
  assert.throws(()=>check({gap:''}));
});
test('one extra send, unauthorized lookup or missing result fails the whole scenario',()=>{
  for(const [id,change] of [['chat.unknown',{sends:2}],['chat.revoked',{reads:1}],['chat.accepted',{result:'completed'}]]){
    const actual=require('./chat.check.cjs')(examples);
    actual.set(id,{...actual.get(id),...change});
    assert.throws(()=>compare(examples,actual),new RegExp(id));
  }
});
test('an unrelated commit is allowed, changed backend evidence needs review',()=>{
  const p=pilot.provider;
  checkSources(p,'new',(_,file)=>file);
  assert.throws(()=>checkSources(p,'new',(rev,file)=>file===p.references?rev:file),/Backend changed/);
});
