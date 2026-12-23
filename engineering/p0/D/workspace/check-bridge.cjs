'use strict';
// Cross-check the assumptions behind the v1 preview against a local Git object.
// A difference requires another UI audit, not a restriction on backend changes.
const assert=require('node:assert/strict');
const {execFileSync}=require('node:child_process');
const git=(...args)=>execFileSync('git',args,{cwd:__dirname,encoding:'utf8'}).trim();
const revision=process.argv[2]||git('rev-parse','--verify','foundation/13-first-handoff^{commit}');
assert.match(revision,/^[0-9a-f]{40}$/, 'Pass a local full commit SHA for the desktop implementation');
const source=path=>git('show',revision+':contracts/'+path);
const {protocol,commands,types}=JSON.parse(source('desktop.schema.json'));
console.log('Checking #9 composer assumptions against',revision);
assert.equal(protocol,1);
assert.deepEqual(Object.fromEntries(Object.entries(commands).map(([k,v])=>[k,[v.input,v.output]])),{
  read:['NoArgs','Reading'],select_report:['Selection','Snapshot'],save:['SaveArgs','i64'],finish:['FinishArgs','()']
});
assert.deepEqual(types.SaveArgs,{change:'Change'});
assert.deepEqual(types.Change,{expected:'i64',scene:'Scene',decision:'Option<Decision>'});
assert.deepEqual(types.Scene,{material:'String',version:'String',paper:'Anchor',draft:'String',note:'Anchor',focus:'String'});
assert.deepEqual(types.Anchor,{start:'u32',end:'u32',direction:'String',scroll:'u32'});
assert.match(source('src/desktop.rs'),/paper:scale/);
console.log('PASS v1 command signatures and reading scene shape. No runtime connection tested.');
