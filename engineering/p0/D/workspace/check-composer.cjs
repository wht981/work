'use strict';
const assert=require('node:assert/strict');
const {join}=require('node:path');
const {pathToFileURL}=require('node:url');
const {chromium}=require('playwright');
const {withPage}=require(join(process.env.WORK_MAIN,'tools/quiet/web.cjs'));
const home=pathToFileURL(join(__dirname,'trial.html')).href;

async function check(p){
  const {width,height}=p.viewportSize(),errors=[];
  p.on('pageerror',e=>errors.push(e.message));
  p.on('request',r=>{if(!r.url().startsWith('file:'))errors.push(r.url());});
  p.setDefaultTimeout(4000);
  if(width===390)await p.emulateMedia({reducedMotion:'reduce'});
  const by=s=>p.locator(s),click=s=>by(s).first().click(),key=k=>p.keyboard.press(k);
  const input=by('#draft'),editor=by('#composer .editor'),menu=by('#composeMenu');
  const state=()=>input.evaluate(e=>[e.value,e.selectionStart,e.selectionEnd,e.selectionDirection,e.scrollTop,document.activeElement===e]);
  const bounds=async()=>{
    await editor.evaluate(async e=>{
      await new Promise(done=>requestAnimationFrame(()=>requestAnimationFrame(done)));
      await Promise.all(e.getAnimations().map(a=>a.finished.catch(()=>{})));
    });
    return editor.boundingBox();
  };
  const choice=name=>'[data-choice="'+name+'"]';
  const change=async name=>{await click('#route');await click(choice(name));};
  const recipient=()=>by('#route .recipient').innerText();
  const count=()=>by('#stream .ask').count();
  const add='.tools button:first-child';
  await p.goto(home);await by('#route .recipient').waitFor();
  const original=await input.elementHandle();
  const idle=await bounds();
  assert.equal(await recipient(),'Director');assert.equal(idle.height,54);
  assert.equal(await by('#send').isDisabled(),true);
  await input.click();
  const active=await bounds();
  assert.ok(active.height>idle.height);
  assert.ok(Math.abs(idle.y+idle.height-active.y-active.height)<1);
  if(width===390)assert.equal(await editor.evaluate(e=>getComputedStyle(e).transitionDuration),'0s');
  await key('Escape');assert.equal((await bounds()).height,idle.height);
  await change('Claude Code');await key('Escape');await bounds();
  assert.ok(await by('#route .recipient').evaluate(e=>e.scrollWidth<=e.clientWidth+1&&e.parentElement.getBoundingClientRect().left>=document.getElementById('draft').getBoundingClientRect().right));
  await change('OpenCode');assert.equal(await recipient(),'OpenCode');
  const text='如果两个会话都在等……\n'+'先看依据，再决定。\n'.repeat(22);
  await input.fill(text);
  assert.ok((await bounds()).height>active.height);
  await input.evaluate(e=>{e.setSelectionRange(2,6,'backward');e.scrollTop=57;});
  const before=await state();
  assert.deepEqual(before,[text,2,6,'backward',57,true]);
  await change('Codex');
  assert.equal(await recipient(),'Codex');assert.deepEqual(await state(),before);
  await click('#route');await key('ArrowDown');await key('Enter');
  assert.equal(await recipient(),'OpenCode');assert.deepEqual(await state(),before);
  await click('#route');await key('Escape');assert.deepEqual(await state(),before);
  await change('options');
  await by('#model').selectOption('DeepSeek V3');await click('#modal [type=submit]');
  assert.deepEqual(await state(),before);
  await change('Director');await change('OpenCode');
  assert.match(await by('#route').getAttribute('title'),/DeepSeek V3/);
  await click(add);await click(choice('WK-42'));
  assert.match(await by('#contextLine').innerText(),/WK-42 · C 版/);assert.deepEqual(await state(),before);
  await click('#writeSize');assert.ok((await bounds()).height>height*.48);
  await click('#route');
  const rect=await menu.boundingBox();
  assert.ok(rect.x>=0&&rect.y>=0&&rect.x+rect.width<=width&&rect.y+rect.height<=height);
  assert.ok(await menu.evaluate(e=>e.scrollHeight<=e.clientHeight+1));
  await click(choice('Claude Code'));assert.equal(await recipient(),'Claude Code');
  assert.deepEqual(await state(),before);
  await key('Escape');await bounds();assert.deepEqual(await state(),before);
  await click(add);await click(choice('new'));
  assert.equal(await by('#owner').inputValue(),'0');
  await key('Escape');assert.deepEqual(await state(),before);
  await click('#unquote');assert.ok(await by('#contextLine').isHidden());
  await click(add);await click(choice('WK-42'));
  await click('.coordination [data-do=detail]');await key('Escape');
  assert.deepEqual(await state(),before);
  if(width<781)await click('#showRail');
  await click('#sessionTab');await click('#project-1 [data-chat="2"] .session');
  assert.equal(await input.inputValue(),'');assert.equal(await recipient(),'Codex');
  assert.ok(await by('#contextLine').isHidden());
  await input.fill('另一段对话');await click('#back');
  assert.deepEqual(await state(),before);assert.equal(await recipient(),'Claude Code');
  assert.ok(await by('#contextLine').isVisible());assert.equal(await count(),1);
  assert.ok(await original.evaluate(e=>e===document.querySelector('#draft')));
  await input.fill('');
  const cdp=await p.context().newCDPSession(p);
  await cdp.send('Input.imeSetComposition',{text:'选词',selectionStart:2,selectionEnd:2});
  await key('Enter');assert.equal(await count(),1);
  await cdp.send('Input.insertText',{text:'选词'});await key('Shift+Enter');
  await p.keyboard.insertText('下一行 <测试>');
  assert.match(await input.inputValue(),/\n下一行/);
  await key('Enter');assert.equal(await count(),2);assert.equal(await input.inputValue(),'');
  assert.ok(await by('#contextLine').isHidden());
  await change('Director');
  assert.match(await by('.author').last().innerText(),/Claude Code/);
  assert.match(await by('.ask').last().innerText(),/WK-42[\s\S]+下一行 <测试>/);
  await input.fill('模拟消息');await click('#send');assert.equal(await count(),3);
  assert.match(await by('.author').last().innerText(),/Director/);
  assert.match(await by('.author').first().innerText(),/Director/);
  assert.ok(await editor.evaluate(e=>e.scrollWidth<=e.clientWidth+1&&document.body.scrollWidth<=innerWidth));
  await input.fill('刷新不保留');await p.reload();await by('#route .recipient').waitFor();
  assert.equal(await input.inputValue(),'');assert.equal(await count(),1);
  if(width===1240){
    // Shared semantic colors propagate without importing local list overrides.
    await p.evaluate(()=>sessionStorage.setItem('work.d25.list-trial.appearance',JSON.stringify({
      shared:{active:'#245538',controls:'#123456',status:'#485159'},local:{current:'#935566',selected:'#848484'}
    })));
    await p.reload();
    await p.waitForFunction(()=>document.body.style.getPropertyValue('--work-active')==='#245538');
    await by(add).evaluate(el=>Promise.all(el.getAnimations().map(a=>a.finished)));
    assert.deepEqual(await input.evaluate(el=>[getComputedStyle(el).color,getComputedStyle(el,'::placeholder').color,
      getComputedStyle(document.querySelector('.tools button')).color,document.body.style.getPropertyValue('--list-current')]),
      ['rgb(36, 85, 56)','rgb(72, 81, 89)','rgb(18, 52, 86)','#935566']);
  }
  assert.deepEqual(errors,[]);
  console.log('PASS composer',width,'expand, route, model, reference, switch, selection, IME events, history, reset');
}
(async()=>{
  assert.ok(process.env.WORK_TEST_ROOT&&process.env.WORK_QUIET==='1');
  for(const [width,height] of [[1240,820],[390,740],[320,568]])await withPage(chromium,check,{channel:'chrome',viewport:{width,height}});
})().catch(e=>{console.error(e);process.exitCode=1;});
