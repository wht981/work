'use strict';
// Local design examples are trusted code from this checkout. Read other revisions
// as data only. No checkout, compilation or invocation of a provider is required.
const assert=require('node:assert/strict');
const {execFileSync}=require('node:child_process');
const {statSync}=require('node:fs');
const {resolve}=require('node:path');
const {kinds}=require('../sync/kinds.json');
const git=(...args)=>execFileSync('git',args,{cwd:__dirname,encoding:'utf8'}).trim();
const sha=/^[0-9a-f]{40}$/;
function validate(record,examples,seen){
  const ids=new Set();
  for(const {id,group,name,hint,fixture,expect} of examples){
    assert.ok(id.startsWith(record.id+'.')&&!seen.has(id),'duplicate or invalid ID '+id);
    for(const field of [group,name,hint,fixture,expect?.result])assert.ok(typeof field==='string'&&field.trim(),id);
    const counts=Object.keys(expect).filter(key=>key!=='result');
    assert.ok(counts.length,'missing effect count '+id);
    for(const key of counts)assert.ok(Number.isSafeInteger(expect[key])&&expect[key]>=0,id);
    seen.add(id);ids.add(id);
  }
  assert.ok(ids.size&&record.consumers.length&&record.need&&record.owner);
  const used=new Set();
  for(const c of record.consumers){
    assert.ok(Object.hasOwn(kinds,c.kind)&&c.name,'unknown consumer '+c.kind);
    assert.ok(c.uses==='*'||(Array.isArray(c.uses)&&c.uses.length));
    for(const id of c.uses==='*'?ids:c.uses){
      assert.ok(ids.has(id),'missing case '+id);used.add(id);
    }
  }
  assert.deepEqual(used,ids,'unused case');
  for(const key of ['spec','entry','browser','cases','behavior'])
    assert.ok(statSync(resolve(__dirname,record[key])).isFile(),key);
  assert.ok(record.gap||record.integration,'missing open questions');
  const {provider,api,integration}=record;
  if(provider){
    assert.match(provider.revision,sha);
    assert.ok(provider.owner&&provider.scope&&provider.feedback&&provider.watch.includes(provider.references));
  }
  assert.ok(Object.hasOwn(record,'api')&&Object.hasOwn(record,'integration'));
  if(api!==null){
    assert.ok(provider&&api.command&&Array.isArray(api.types)&&api.types.length&&api.doc&&api.compatibility);
    assert.match(api.revision,sha);
  }
  if(integration!==null){
    assert.ok(api&&integration.test&&integration.evidence&&integration.result);
    assert.ok(Array.isArray(integration.cases)&&integration.cases.length);
    for(const id of integration.cases)assert.ok(ids.has(id),'unregistered integration case');
    assert.equal(integration.apiRevision,api.revision,'integration for a different API version');
    assert.match(integration.revision,sha);
  }
}
function compare(examples,observed){
  assert.equal(observed.size,examples.length);
  for(const item of examples)assert.deepEqual(observed.get(item.id),item.expect,item.id);
}
function checkSources(provider,rev,readId){
  const changed=provider.watch.filter(file=>readId(rev,file)!==readId(provider.revision,file));
  assert.deepEqual(changed,[],'Backend changed. Review these sources before updating the evidence: '+changed.join(', '));
}
function inspect(record,examples,pinned){
  const p=record.provider;
  if(!p)return console.log('No provider confirmation.');
  const rev=pinned?p.revision:git('rev-parse','--verify',p.branch+'^{commit}');
  checkSources(p,rev,(sha,path)=>git('rev-parse','--verify',sha+':'+path));
  const refs=git('show',rev+':'+p.references);
  for(const item of examples)if(item.reference)assert.ok(refs.includes(item.reference),item.id+' missing reference');
  if(p.check)execFileSync(process.execPath,[resolve(__dirname,p.check),rev],{stdio:'inherit'});
}
function run(pinned){
  const seen=new Set();
  for(const record of require('./registry.json')){
    const cases=require(record.cases);
    validate(record,cases,seen);
    compare(cases,require(record.behavior)(cases));
    console.log('PASS',record.id,cases.length,'synthetic cases',record.consumers.map(c=>kinds[c.kind]+' · '+c.name).join(' / '));
    inspect(record,cases,pinned);
    if(record.api){
      const api=record.api;
      const schema=JSON.parse(git('show',api.revision+':contracts/desktop.schema.json'));
      assert.ok(Object.hasOwn(schema.commands,api.command));
      for(const key of api.types)assert.ok(Object.hasOwn(schema.types,key));
      assert.ok(git('show',api.revision+':'+api.doc).includes(api.command));
    }
    if(record.integration){
      const i=record.integration;
      for(const file of [i.test,i.evidence])assert.ok(git('show',i.revision+':'+file).length);
      console.log('Recorded evidence only, not rerun:',i.cases.join(' '));
    }
    console.log('API:',record.api?.command||'unconfirmed','/ integration:',record.integration?.result||'untested',record.gap||'');
  }
}
module.exports={validate,compare,checkSources};
if(require.main===module){
  assert.ok(process.argv.length===2||(process.argv.length===3&&process.argv[2]==='--pinned'));
  run(process.argv[2]==='--pinned');
}
