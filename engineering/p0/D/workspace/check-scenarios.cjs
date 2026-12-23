'use strict';
const assert=require('node:assert/strict');
const {join}=require('node:path');
const {pathToFileURL}=require('node:url');
const {chromium}=require('playwright');
const {withPage}=require(join(process.env.WORK_MAIN,'tools/quiet/web.cjs'));
const cases=require('../collab/chat.js');
const entry=pathToFileURL(join(__dirname,'scenarios.html')).href;
async function check(p){
  const {width}=p.viewportSize(),errors=[];
  p.on('pageerror',e=>errors.push(e.message));
  p.on('request',r=>{if(!r.url().startsWith('file:'))errors.push(r.url());});
  p.setDefaultTimeout(5000);
  if(width===320)await p.emulateMedia({reducedMotion:'reduce'});
  const by=sel=>p.locator(sel),click=sel=>by(sel).click(),key=k=>p.keyboard.press(k);
  const input=by('#draft'),send=by('#send'),note=by('#trialNote'),action='#trialNote button';
  const count=()=>by('#stream .ask').count();
  const choose=async id=>{await click('#chooseScene');await click('[data-scene="'+id+'"]');};
  const saved=()=>input.evaluate(e=>[e.value,e.selectionStart,e.selectionEnd,e.selectionDirection,document.activeElement===e]);
  const fit=async sel=>assert.ok(await by(sel).evaluate(e=>e.scrollWidth<=e.clientWidth+1),sel);
  await p.goto(entry);await by('#scenePicker').waitFor();
  assert.deepEqual(await by('[data-scene]').evaluateAll(rows=>rows.map(e=>e.dataset.scene)),cases.map(x=>x.id));
  await fit('.sceneList');await key('Escape');
  await input.fill('请确认输入框有没有重复发送。');
  await input.evaluate(e=>e.setSelectionRange(1,5,'backward'));
  const original=await saved();
  await click('#chooseScene');await key('Escape');assert.deepEqual(await saved(),original);
  for(const item of cases.filter(x=>x.expect.result==='blocked')){
    await choose(item.id);assert.deepEqual(await saved(),original);
    assert.ok(await send.isDisabled());assert.ok(await by('#route').isHidden());
    await p.evaluate(()=>run('send'));assert.equal(await count(),1);
    await click(action);assert.deepEqual(await saved(),original);assert.equal(await count(),1);
  }
  await choose('chat.unknown');
  await key('Enter');assert.deepEqual(await saved(),original);
  assert.equal(await note.getAttribute('data-result'),'unknown');
  assert.ok(await send.isDisabled());await fit('#trialNote');await fit('#composer footer');
  await p.evaluate(()=>run('send'));assert.equal(await count(),1);
  await click('#compareIPC');assert.ok(await note.isHidden());
  await click('#compareIPC');assert.ok(await send.isDisabled());assert.deepEqual(await saved(),original);
  if(width<781)await click('#showRail');
  await click('#sessionTab');await click('#project-1 [data-chat="1"] .session');
  assert.ok(await note.isHidden());await input.fill('独立的草稿');assert.ok(await send.isEnabled());
  await click('#back');assert.deepEqual(await saved(),original);assert.ok(await send.isDisabled());
  await input.fill('失联后继续写的新内容');
  await click(action);assert.match(await note.innerText(),/仍未查到/);
  await click(action);assert.match(await note.innerText(),/已受理/);
  assert.equal(await input.inputValue(),'失联后继续写的新内容');
  assert.ok(await send.isDisabled());assert.equal(await count(),1);
  await click('#chooseScene');assert.match(await by('.sceneTrace').innerText(),/发送 1 次 · 核对 2 次/);
  await key('Escape');await click(action);assert.ok(await send.isEnabled());
  for(const [id,match,n] of [['revoked',/已撤销/,1],['expired',/已过期/,1],['accepted',/已受理/,1],['not-sent',/确定未发出/,0]]){
    await choose('chat.'+id);await click('#send');
    assert.match(await note.innerText(),match);assert.equal(await by(action).innerText(),'重置演练');
    await p.evaluate(()=>run('send'));assert.equal(await count(),1);
    await click('#chooseScene');
    assert.ok((await by('.sceneTrace').innerText()).includes('发送 '+n+' 次 · 核对 0 次'));
    await key('Escape');await click(action);assert.equal(await count(),1);
  }
  await choose('chat.ready');await key('Enter');assert.equal(await count(),2);
  await p.route('**/collab/chat.js',r=>r.abort());await p.reload();
  await by('#composer.conversation').waitFor();await input.fill('缺少样例');await key('Enter');
  assert.ok(await send.isDisabled());assert.ok(await by('#chooseScene').isHidden());assert.equal(await count(),1);
  assert.deepEqual(errors,[]);
  console.log('PASS scenarios',width,'10 cases, disabled actions, session isolation, focus, lookup only, zero network');
}
(async()=>{
  assert.ok(process.env.WORK_TEST_ROOT&&process.env.WORK_QUIET==='1');
  for(const [width,height] of [[1240,820],[320,568],[390,740]])await withPage(chromium,check,{channel:'chrome',viewport:{width,height}});
})().catch(e=>{console.error(e);process.exitCode=1;});
