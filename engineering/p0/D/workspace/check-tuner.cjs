'use strict';
const assert=require('node:assert/strict');
const {join}=require('node:path');
const {pathToFileURL}=require('node:url');
const {chromium}=require('playwright');
const {withPage}=require(join(process.env.WORK_MAIN,'tools/quiet/web.cjs'));

async function check(p){
  const {width}=p.viewportSize(),errors=[];
  p.on('pageerror',e=>errors.push(e.stack));
  p.on('request',r=>{if(!r.url().startsWith('file:'))errors.push(r.url());});
  p.setDefaultTimeout(4500);
  const by=s=>p.locator(s).first(), go=file=>p.goto(pathToFileURL(join(__dirname,file)).href);
  const style=(s,key)=>by(s).evaluate((e,k)=>getComputedStyle(e)[k],key);
  const chat='#project-1 [data-chat="2"] .session .clip',project='#tree .work-project strong';
  const task='#trayRows button.entry:not([aria-current]) strong';
  const align=async(pad,gap)=>{
    await by("#rail").evaluate(el=>Promise.all(el.getAnimations({subtree:true}).filter(a=>Number.isFinite(a.effect.getComputedTiming().endTime)).map(a=>a.finished.catch(()=>{}))));
    const buttons=by('#sessionSheet nav');
    const [create,search]=await buttons.locator('button').evaluateAll(nodes=>nodes.map(b=>{
      const r=document.createRange();
      r.selectNodeContents([...b.childNodes].find(n=>n.nodeType===3&&n.textContent.trim()));
      return [r.getBoundingClientRect().x,b.getBoundingClientRect().y,b.querySelector('svg').getBoundingClientRect().x];
    }));
    assert.ok(create[1]<search[1]);
    const x=pad+16+gap;
    assert.deepEqual([create[0],search[0],create[2],search[2]],[x,x,pad,pad]);
    for(const s of [project,chat])assert.equal((await by(s).boundingBox()).x,x,s);
    assert.equal((await by('#tree .work-project .folder').boundingBox()).x,pad);
    assert.ok(await by('#stylePanel').evaluate(el=>el.scrollWidth<=el.clientWidth));
  };
  await go('tune.html');await by('#stylePanel').waitFor();await by(project).waitFor();
  await align(15,8);
  for(const id of ['#sessionTab','#taskTab']){
    assert.deepEqual(await by(id).evaluate(el=>['::before','::after'].map(p=>getComputedStyle(el,p).content)),['none','none']);
  }
  const selected='#project-1 .session.selected .clip',current='#trayRows button.entry[aria-current] strong';
  const home=()=>by('#tuneBack').click(),group=id=>by('[data-view="'+id+'"]').click();
  const select=id=>by('#styleTarget').selectOption(id);
  const range=async(id,key)=>by('#size-'+id).press(key);
  const expectFont=async(s,values)=>assert.deepEqual(await by(s).evaluate(el=>{
    const css=getComputedStyle(el);return [css.color,css.fontSize,css.fontWeight];
  }),values,s);
  const normal='rgb(96, 102, 107)',dark='rgb(73, 77, 81)',edited='rgb(138, 103, 97)';
  const green='rgb(40, 121, 107)',blue='rgb(52, 93, 159)';
  const regular=[normal,'13.5px','400'],active=[dark,'13.5px','500'];
  assert.equal(await p.locator('#styleInputs input:visible').count(),4);
  await expectFont(chat,regular);await expectFont(project,active);await expectFont(selected,active);
  await range('tone','Home');assert.equal(await style(chat,'color'),'rgb(66, 72, 77)');
  await by('[data-clear=tone]').click();await expectFont(chat,regular);
  await range('emphasis','End');await expectFont(project,[dark,'13.5px','700']);
  await expectFont(chat,regular);await by('[data-clear=emphasis]').click();
  await group('text');await by('#hex-main').fill('#28796B');
  await expectFont(chat,[green,'13.5px','400']);await expectFont(selected,active);
  await by('#taskTab').click();await by(task).waitFor();
  await expectFont(task,[green,'13.5px','400']);await expectFont(current,active);
  await select('active');await by('#hex-active').fill('#345D9F');
  await expectFont(current,[blue,'13.5px','500']);await by('#sessionTab').click();
  await expectFont(selected,[blue,'13.5px','500']);await expectFont(project,active);
  await by('#hex-active').press('Escape');await group('custom');
  assert.equal(await by('#styleTarget').inputValue(),'chat');
  await by('#hex-chat').fill('#xx');assert.equal(await by('#hex-chat').getAttribute('aria-invalid'),'true');
  await by('#hex-chat').press('Enter');assert.equal(await by('#hex-chat').inputValue(),'#28796B');
  const slider=by('.colorLine input[type=range]');
  await slider.press('Home');assert.equal(await style(chat,'color'),'rgb(0, 0, 0)');
  await slider.press('End');assert.equal(await style(chat,'color'),'rgb(255, 255, 255)');
  await by('.colorLine input[type=color]').evaluate(el=>{
    el.value='#8a6761';el.dispatchEvent(new Event('input',{bubbles:true}));
  });
  await expectFont(chat,[edited,'13.5px','400']);
  await home();await range('font','End');await range('density','End');
  await expectFont(chat,[edited,'16px','400']);await expectFont(selected,[blue,'16px','500']);
  await expectFont(project,[dark,'16px','500']);
  await group('text');await by('#hex-main').fill('#345D9F');
  await expectFont(chat,[edited,'16px','400']);await home();
  await group('custom');await range('chat-weight','End');await range('chat-height','Home');
  await expectFont(chat,[edited,'16px','800']);await select('task');await by(task).waitFor();
  await expectFont(task,[blue,'16px','400']);
  assert.equal(await style('#trayRows button.entry','minHeight'),'42px');
  await by('[data-part=chat]').click();await by(chat).waitFor();
  assert.equal(await style('#project-1 .session','minHeight'),'28px');
  assert.equal(await style('#tree .work-project [data-action=toggle]','minHeight'),'42px');
  await by('[data-clear=chat]').click();await expectFont(chat,[blue,'16px','800']);
  await by('#inheritAll').click();await expectFont(chat,[blue,'16px','400']);
  assert.equal(await style('#project-1 .session','minHeight'),'42px');
  await select('project');await range('project-weight','Home');await expectFont(project,[dark,'16px','300']);
  await by('#compareStyles').click();await expectFont(chat,regular);await expectFont(project,active);
  await by('#compareStyles').click();await expectFont(project,[dark,'16px','300']);
  await home();await group('spacing');
  for(const end of [false,true]){
    for(const id of ['section','pad','gap','project-gap'])await range(id,end?'End':'Home');
    await align(end?26:12,end?14:4);
    assert.equal(await style('#tree .children','marginBottom'),end?'16px':'0px');
  }
  await home();await group('actions');await select('reference');
  await by('#hex-reference').fill('8A6761');await range('reference-size','End');
  await expectFont('.styleSample span:nth-child(2)',[edited,'18px','400']);
  await by('#resetStyles').click();await expectFont(chat,regular);
  await by('#resetStyles').click();await expectFont(chat,[blue,'16px','400']);
  await p.reload();await by('#stylePanel').waitFor();await by(project).waitFor();
  await expectFont(project,[dark,'16px','300']);await align(26,14);
  await by('#exportStyles').click();
  const data=await by('#downloadStyle').evaluate(el=>JSON.parse(decodeURIComponent(el.href.split(',')[1])));
  assert.equal(Object.keys(data['实际样式']).length,47);
  assert.equal(data['实际样式']['普通会话颜色'],'#345D9F');
  assert.equal(data['共用调整']['主要内容颜色'],'#345D9F');
  assert.deepEqual(data['组件微调'],{'项目名字重':300});
  assert.ok(await by('#styleText').evaluate(el=>el.selectionStart===0&&el.selectionEnd===el.value.length&&el.value.includes('项目名字重')));
  await p.keyboard.press('Escape');await by('#size-font').waitFor();
  await by('#hideStyles').click();await by('#stylePanel').waitFor({state:'hidden'});
  if(width===1270){
    await p.evaluate(()=>{
      sessionStorage.removeItem('work.d24.list-trial.appearance');
      sessionStorage.setItem('work.d23.list-trial.appearance',JSON.stringify({chat:'#28796B','selected-weight':530,pad:20,task:'broken'}));
    });
    await p.reload();await by('#stylePanel').waitFor();await by(project).waitFor();
    await expectFont(chat,regular);
    await group('custom');await by('#restorePrevious').click();await expectFont(chat,[green,'13.5px','400']);
    await expectFont(selected,active);await align(20,8);
    await by('#resetStyles').click();await expectFont(chat,regular);
  }
  await go('trial.html');await by('#tuneStyle').waitFor({state:'attached'});
  assert.ok(await by('#stylePanel').isHidden());
  if(width>780){
    await by('#tuneStyle').click();await by('#stylePanel').waitFor();
    await by('#size-font').press('Escape');assert.ok(await by('#stylePanel').isHidden());
  }
  await go('index.html');assert.equal(await p.locator('#tuneStyle,#stylePanel').count(),0);
  assert.deepEqual(errors,[]);
  console.log('PASS',width,'alignment, 4 basics, shared styles, property overrides, inheritance, compare, undo, reload, export payload, stable isolation');
}
(async()=>{
  assert.ok(process.env.WORK_TEST_ROOT&&process.env.WORK_QUIET==='1');
  for(const [width,height] of [[1270,810],[960,650],[320,568]])await withPage(chromium,check,{channel:'chrome',viewport:{width,height}});
})().catch(e=>{console.error(e);process.exitCode=1;});
