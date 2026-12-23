'use strict';
const assert=require('node:assert/strict');
const {join}=require('node:path');
const {pathToFileURL}=require('node:url');
const {chromium}=require('playwright');
const {withPage}=require(join(process.env.WORK_MAIN,'tools/quiet/web.cjs'));
const home=pathToFileURL(join(__dirname,'trial.html')).href;

async function check(p){
  const {width,height}=p.viewportSize(),errors=[];
  await p.addInitScript(()=>{
    window.micRequests=0;
    if(navigator.mediaDevices)navigator.mediaDevices.getUserMedia=async()=>{
      window.micRequests++;
      throw Error('Unexpected microphone access');
    };
  });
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
  const choose=async(id,name)=>{await click(id);await click(choice(name));};
  const visible=async(id,expected)=>assert.equal(await by(id).isVisible(),expected,id);
  const recipient=()=>by('#route .recipient').innerText();
  const count=()=>by('#stream .ask').count();
  const add='.tools button:first-child';
  await p.goto(home);await by('#route .recipient').waitFor();
  const original=await input.elementHandle();
  const idle=await bounds();
  assert.equal(await recipient(),'Codex');assert.equal(idle.height,54);
  assert.doesNotMatch(await by('#composer').innerText(),/Director/);
  assert.equal(await by('#send').isDisabled(),true);
  await input.click();
  const active=await bounds();
  assert.ok(active.height>idle.height);
  assert.ok(Math.abs(idle.y+idle.height-active.y-active.height)<1);
  if(width===390)assert.equal(await editor.evaluate(e=>getComputedStyle(e).transitionDuration),'0s');
  await click('#route');
  assert.doesNotMatch(await menu.innerText(),/Director|角色/);
  await key('Escape');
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
  await click('#compareIPC');
  assert.deepEqual(await state(),before);
  for(const id of [add,'#route','#pickModel','#pickEffort','#speak'])await visible(id,false);
  assert.ok(await by('#send').isDisabled());
  await p.evaluate(()=>run('send'));
  assert.equal(await count(),1);assert.deepEqual(await state(),before);
  await click('#compareIPC');assert.deepEqual(await state(),before);
  await change('Codex');
  assert.equal(await recipient(),'Codex');assert.deepEqual(await state(),before);
  await click('#route');await key('ArrowDown');await key('Enter');
  assert.equal(await recipient(),'OpenCode');assert.deepEqual(await state(),before);
  await click('#route');await key('Escape');assert.deepEqual(await state(),before);
  await visible('#speak',true);await visible('#pickEffort',false);
  await choose('#pickModel','DeepSeek V3');
  await visible('#pickEffort',true);
  await click('#pickEffort');
  assert.match(await menu.innerText(),/模型变体/);assert.doesNotMatch(await menu.innerText(),/Effort/);
  await click(choice('fast'));
  await click(add);assert.match(await menu.innerText(),/命令/);assert.doesNotMatch(await menu.innerText(),/插件/);await click(choice('0'));
  assert.match(await by('#contextLine').innerText(),/查找文档/);
  await change('Codex');
  await visible('#speak',true);await visible('#pickEffort',true);
  await visible('#contextLine',false);
  await click(add);assert.match(await menu.innerText(),/审查代码/);assert.doesNotMatch(await menu.innerText(),/已停用/);await click(choice('0'));
  await choose('#pickEffort','High');await choose('#pickModel','GPT-5 mini');
  await click('#pickEffort');assert.doesNotMatch(await menu.innerText(),/High/);await key('Escape');
  await choose('#pickModel','GPT-5');assert.match(await by('#pickEffort').getAttribute('title'),/High/);
  await click('#speak');assert.match(await menu.innerText(),/麦克风未开启/);await click(choice('cancel'));
  assert.deepEqual(await state(),before);
  await change('OpenCode');
  assert.match(await by('#pickModel').innerText(),/DeepSeek V3/);
  assert.match(await by('#pickEffort').getAttribute('title'),/变体 · fast/);
  assert.match(await by('#contextLine').innerText(),/查找文档/);
  await choose(add,'quote');
  assert.match(await by('#contextLine').innerText(),/行距和图标/);assert.deepEqual(await state(),before);
  await click('#writeSize');assert.ok((await bounds()).height>height*.48);
  await click('#route');
  const rect=await menu.boundingBox();
  assert.ok(rect.x>=0&&rect.y>=0&&rect.x+rect.width<=width&&rect.y+rect.height<=height);
  assert.ok(await menu.evaluate(e=>e.scrollHeight<=e.clientHeight+1));
  await click(choice('Claude Code'));assert.equal(await recipient(),'Claude Code');
  assert.deepEqual(await state(),before);
  await key('Escape');await bounds();assert.deepEqual(await state(),before);
  await visible('#pickEffort',false);await visible('#speak',true);
  assert.doesNotMatch(await by('#contextLine').innerText(),/查找文档|审查代码/);
  await choose('#pickModel','Opus');await visible('#pickEffort',true);
  await choose('#pickEffort','Medium');
  await click('#unquote');assert.ok(await by('#contextLine').isHidden());
  await choose(add,'quote');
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
  await input.fill('起点终点');await input.evaluate(e=>e.setSelectionRange(2,2));
  await choose('#speak','insert');
  assert.equal(await input.inputValue(),'起点请把这两种方案的差异整理成三点。终点');
  assert.equal(await count(),1);
  await input.fill('');
  const cdp=await p.context().newCDPSession(p);
  await cdp.send('Input.imeSetComposition',{text:'选词',selectionStart:2,selectionEnd:2});
  await key('Enter');assert.equal(await count(),1);
  await cdp.send('Input.insertText',{text:'选词'});await key('Shift+Enter');
  await p.keyboard.insertText('下一行 <测试>');
  assert.match(await input.inputValue(),/\n下一行/);
  await key('Enter');assert.equal(await count(),2);assert.equal(await input.inputValue(),'');
  assert.ok(await by('#contextLine').isHidden());
  await change('Codex');
  assert.match(await by('.source').last().innerText(),/Claude Code · Opus · Effort · Medium/);
  assert.ok(await by('#contextLine').isHidden());
  assert.match(await by('.author').last().innerText(),/Claude Code/);
  assert.match(await by('.ask').last().innerText(),/行距和图标[\s\S]+下一行 <测试>/);
  await input.fill('模拟消息');await click('#send');assert.equal(await count(),3);
  assert.match(await by('.author').last().innerText(),/Codex/);
  assert.match(await by('.author').first().innerText(),/Director/);
  assert.ok(await editor.evaluate(e=>e.scrollWidth<=e.clientWidth+1&&document.body.scrollWidth<=innerWidth));
  assert.equal(await p.evaluate(()=>window.micRequests),0);
  await click('#compareIPC');await input.fill('只写在本页');await key('Enter');
  assert.equal(await count(),3);assert.equal(await input.inputValue(),'只写在本页\n');
  assert.ok(await by('#send').isDisabled());
  if(width===1240){
    await click('[data-do=newChat]');
    assert.equal(await by('#newRoute').count(),0);
    assert.match(await by('#modal').innerText(),/暂不能发送/);
    await key('Escape');
  }
  await click('#compareIPC');assert.equal(await input.inputValue(),'只写在本页\n');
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
  await p.goto(pathToFileURL(join(__dirname,'composer.html')).href);
  await by('#route .recipient').waitFor();
  await by('#pickModel').waitFor();
  assert.equal(await recipient(),'Codex');
  assert.match(await by('#title').innerText(),/输入框与快捷键/);
  assert.doesNotMatch(await by('#composer').innerText(),/Director/);
  if(width<781)await click('#showRail');
  await click('[data-do=newChat]');
  assert.doesNotMatch(await by('#newRoute').innerText(),/Director/);
  await by('#newRoute').selectOption('Claude Code');await click('#modal [type=submit]');
  assert.equal(await recipient(),'Claude Code');await visible('#pickEffort',false);
  if(width===1240){
    await p.emulateMedia({reducedMotion:'reduce'});
    for(const [client,name] of [['Codex','GPT-5 mini'],['Claude Code','Opus'],['OpenCode','DeepSeek V3']]){
      await change(client);await choose('#pickModel',name);
      for(const w of [320,350,369,390,430,460,461,490,560,780,781,795,825,850,915,1180]){
        await p.setViewportSize({width:w,height:568});
        const ed=await bounds();
        const bad=await editor.evaluate((el,box)=>{
          const input=el.querySelector('textarea').getBoundingClientRect();
          return [...el.querySelectorAll('.tools button')].filter(b=>b.offsetWidth).filter(b=>{
            const r=b.getBoundingClientRect();
            return r.x<box.x||r.right>box.x+box.width||r.y<input.bottom-.5||r.bottom>box.y+box.height;
          }).map(b=>b.id);
        },ed);
        assert.deepEqual(bad,[],client+' at '+w);
      }
    }
  }
  if(width===390){
    await p.route('**/composer-samples.js',route=>route.abort());
    await p.reload();await by('#composer.conversation').waitFor();
    await input.fill('未取得能力');await key('Enter');
    assert.ok(await by('#send').isDisabled());assert.equal(await count(),1);
    await visible('#route',false);await visible('#compareIPC',false);
    assert.match(await by('#composer footer').innerText(),/样例未加载/);
  }
  assert.deepEqual(errors,[]);
  console.log('PASS composer',width,'expand, harness, model, effort, mic, tools, reference, switch, selection, IME events, history, reset');
}
(async()=>{
  assert.ok(process.env.WORK_TEST_ROOT&&process.env.WORK_QUIET==='1');
  for(const [width,height] of [[1240,820],[390,740],[320,568]])await withPage(chromium,check,{channel:'chrome',viewport:{width,height}});
})().catch(e=>{console.error(e);process.exitCode=1;});
