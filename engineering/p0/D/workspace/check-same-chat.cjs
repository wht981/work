'use strict';
const assert=require('node:assert/strict');
const {join}=require('node:path');
const {pathToFileURL}=require('node:url');
const create=require('./composer-demo.js');
const replay=require('./same-chat.js');
const cases=require('../collab/chat.js');
const expected=cases.find(c=>c.id==='chat.unknown').expect;

function start(){
  const r=replay(create,cases);
  assert.ok(r.send());assert.ok(!r.send());
  const before=r.view();
  r.switchTo('B');
  assert.deepEqual(r.lookup(),[]);
  assert.equal(r.view().m1,'结果未知');
  assert.equal(r.view().reads,1);
  r.switchTo('A');
  assert.equal(r.view().current.chat,before.current.chat);
  assert.equal(r.view().current.sequence,3);
  assert.equal(r.view().sends,1);
  assert.equal(r.view().reads,1);
  return r;
}
for(const reverse of [false,true]){
  const r=start(),batch=r.lookup(),[catalog,receipt]=batch;
  const before=r.view();
  assert.equal(before.selection,null);assert.equal(before.canWrite,false);
  for(const wrong of [{chat:'Z'},{message:'M2'},{thread:'fork'},{harness:'B'},{attempt:'T2'},{version:'C'},{id:' '}]){
    assert.equal(r.deliver({...receipt,...wrong}),false);
  }
  assert.deepEqual(r.view(),before);
  // Two deliveries in one turn. The route and the original attempt have different keys.
  if(reverse)batch.reverse();
  for(const event of batch){
    assert.equal(r.deliver(event),event===receipt);
    assert.equal(r.view().selection,null);
    assert.equal(r.view().canWrite,false);
    assert.deepEqual(r.view().models,[]);
  }
  assert.equal(r.deliver(receipt),false);
  assert.equal(r.deliver(catalog),false);
  assert.deepEqual(r.lookup(),[]);assert.equal(r.send(),false);
  assert.deepEqual(r.view(),{...before,m1:'已受理',receipt:'ack-T1'});
  assert.equal(r.wire.sent[0].text,'请复核 B 版');
  for(const request of r.wire.reads)assert.equal(request,r.wire.sent[0]);
  assert.deepEqual({sends:r.wire.sent.length,reads:r.wire.reads.length,result:r.wire.result},expected);
  assert.deepEqual(expected,{sends:1,reads:2,result:'accepted'});
}
{
  const r=start(),[old]=r.lookup();
  const fresh={...old,...r.view().current,models:['m9']};
  for(const wrong of [{sequence:1},{chat:'Z'},{harness:'B'},{thread:'fork'},{allowed:false},{expires:4}]){
    assert.equal(r.deliver({...fresh,...wrong}),false);
  }
  assert.deepEqual(r.view().models,[]);
  assert.ok(r.deliver(fresh));assert.ok(!r.deliver(old));
  assert.deepEqual(r.view().models,['m9']);
  assert.equal(r.view().selection,null);assert.equal(r.view().canWrite,false);
}
console.log('PASS chat.unknown W A1→B2→A3 · both orders · stale/expired/denied ignored · only T1 accepted · 1 send / 2 reads');

async function browser(){
  assert.ok(process.env.WORK_TEST_ROOT&&process.env.WORK_QUIET==='1');
  const {chromium}=require('playwright');
  const {withPage}=require(join(process.env.WORK_MAIN,'tools/quiet/web.cjs'));
  for(const [width,height] of [[1240,820],[320,568]])await withPage(chromium,async p=>{
    const errors=[];
    p.on('pageerror',e=>errors.push(e.message));
    p.on('request',r=>{if(!r.url().startsWith('file:'))errors.push(r.url());});
    await p.goto(pathToFileURL(join(__dirname,'same-chat.html')).href);
    const next=p.locator('#advance'),input=p.locator('#draft');
    const state=()=>input.evaluate(el=>[el.value,el.selectionStart,el.selectionEnd,el.selectionDirection,el.scrollTop,document.activeElement===el]);
    await next.click();
    await input.fill('先确认第一处改动。');
    await input.evaluate(el=>el.setSelectionRange(1,5,'backward'));
    const first=await state();
    await next.click();assert.deepEqual(await state(),first);
    assert.match(await p.locator('[aria-current]').innerText(),/^B/);
    await next.press('Enter');assert.deepEqual(await state(),first);
    assert.match(await p.locator('#receipt').innerText(),/结果未知/);
    await input.fill('改写草稿并保留选区。\n'.repeat(18));
    await input.evaluate(el=>{el.setSelectionRange(24,31,'backward');el.scrollTop=36;});
    const edited=await state();
    assert.deepEqual(edited.slice(1),[24,31,'backward',36,true]);
    await next.click();assert.deepEqual(await state(),edited);
    assert.match(await p.locator('[aria-current]').innerText(),/A · 第 3 次/);
    await next.click();assert.deepEqual(await state(),edited);
    assert.match(await p.locator('#receipt').innerText(),/已受理 · A \/ T1/);
    assert.match(await p.locator('#counts').innerText(),/发送 1 次 · 核对 2 次/);
    assert.match(await p.locator('#model').innerText(),/未选择 · 未获新发送权限/);
    assert.ok(await p.evaluate(()=>document.body.scrollWidth<=innerWidth));
    assert.deepEqual(errors,[]);
    console.log('PASS',width,'new M2, backward selection, focus, scroll, keyboard, no external request');
  },{channel:'chrome',viewport:{width,height}});
}
if(process.argv.includes('--browser'))browser().catch(e=>{console.error(e);process.exitCode=1;});
