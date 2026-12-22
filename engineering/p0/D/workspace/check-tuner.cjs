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
  await align(19,9);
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
  const normal='rgb(132, 137, 141)',dark='rgb(129, 132, 135)',edited='rgb(138, 103, 97)';
  const green='rgb(40, 121, 107)',blue='rgb(52, 93, 159)';
  const regular=[normal,'13.5px','390'],active=['rgb(43, 44, 45)','13.5px','400'],heading=[dark,'13.5px','510'];
  assert.equal(await p.locator('#styleInputs input:visible').count(),4);
  await expectFont(chat,regular);await expectFont(project,heading);await expectFont(selected,active);
  // Both sheets must start at the same pixel and keep the same columns after tuning.
  const toolbar=async()=>{
    await by('#rail').evaluate(el=>Promise.all(el.getAnimations({subtree:true}).filter(a=>Number.isFinite(a.effect.getComputedTiming().endTime)).map(a=>a.finished.catch(()=>{}))));
    return p.locator('#sheets nav:visible button:visible').evaluateAll(buttons=>buttons.map(b=>{
      const text=document.createRange();
      text.selectNodeContents([...b.childNodes].find(n=>n.nodeType===3&&n.textContent.trim()));
      const r=b.getBoundingClientRect(),css=getComputedStyle(b);
      return [r.y,r.height,b.querySelector('svg').getBoundingClientRect().x,text.getBoundingClientRect().x,
        b.parentElement.getBoundingClientRect().bottom,css.fontSize,css.fontWeight,css.color];
    }));
  };
  await by('#exportStyles').click();
  const seed=await by('#downloadStyle').evaluate(el=>JSON.parse(decodeURIComponent(el.href.split(',')[1])));
  assert.deepEqual(seed['基础'],{'字体大小':'13.5px','文字明暗':'-6','强调字重':510,'列表行高':'31px'});
  assert.deepEqual(seed['共用调整'],{
    '主要内容颜色':'#84898D','主要内容字重':390,'结构标题颜色':'#818487','当前内容颜色':'#2B2C2D','当前内容字重':400,
    '浮窗操作颜色':'#7F908C','浮窗操作字号':'11.5px','浮窗操作字重':550,'状态说明颜色':'#888C90','状态说明字号':'11.5px',
    '左侧留白':'19px','图文间距':'9px','分区留白':'6px','展开组尾间距':'7px'
  });
  await by('#exportStyles').click();
  for(const n of [3,5,2]){
    await by('#layout').click();await by('#quantity [data-count="'+n+'"]').click();
    await toolbar();
    const widths=await p.locator('#switcher button:visible').evaluateAll(nodes=>nodes.map(b=>b.getBoundingClientRect().width));
    assert.equal(widths.length,n);
    assert.ok(widths.slice(1).every(v=>Math.abs(widths[1]-v)<1));
    assert.ok(n===2?Math.abs(widths[0]-widths[1])<1:widths[0]>widths[1]);
    assert.ok(await by('#switcher').evaluate(el=>el.scrollWidth<=el.clientWidth+1));
    if(n===5){
      await by('#dailyTab').hover();await by('#tabName.on').waitFor();
      assert.equal(await by('#tabName').innerText(),'每日研究简报');
    }
  }
  await by('#sessionTab').press('ArrowRight');await by('#taskTab[aria-selected=true]').waitFor();
  await by('#taskTab').press('ArrowLeft');await by('#sessionTab[aria-selected=true]').waitFor();
  const baseline=await toolbar();
  assert.equal(baseline.length,2);assert.ok(baseline[0][0]<baseline[1][0]);
  assert.deepEqual(baseline[0].slice(1,4),[31,19,44]);
  await by('#taskTab').click();assert.deepEqual(await toolbar(),baseline);
  assert.deepEqual(await p.locator('#tray nav button:visible').allTextContents(),['新建任务','看板']);
  await group('top');
  await range('tab-height','End');await range('tab-radius','Home');await range('tab-space','End');
  await by('#hex-tabOn').fill('#28796B');
  await by('#hex-paper').fill('#FAF7F2');await by('#hex-strip').fill('#EFEFEF');
  await by('[data-top=tabOff]').click();await by('#hex-tabOff').fill('#345D9F');
  await by('[data-top=controls]').click();await by('#hex-controls').fill('#8A6761');
  await range('nav-height','End');await range('nav-pad','End');
  const altered=await toolbar();
  assert.equal(altered[0][1],42);assert.equal(altered[0][7],edited);
  assert.equal(await style('#taskTab','color'),green);
  assert.equal(await style('#sessionTab','color'),blue);
  assert.equal(await style('#taskTab','borderTopLeftRadius'),'0px');
  assert.equal(await style('#sheets','backgroundColor'),'rgb(250, 247, 242)');
  assert.equal(await style('#rail','backgroundColor'),'rgb(239, 239, 239)');
  await by('#sessionTab').click();assert.deepEqual(await toolbar(),altered);
  assert.equal(await style('#sessionTab','color'),green);assert.equal(await style('#taskTab','color'),blue);
  for(const id of ['#sessionTab','#taskTab'])assert.equal(await style(id,'height'),'42px');
  await by('#resetStyles').click();await home();
  assert.deepEqual(await toolbar(),baseline);
  await range('tone','Home');assert.equal(await style(chat,'color'),'rgb(108, 113, 117)');
  await by('[data-clear=tone]').click();await expectFont(chat,regular);
  await range('emphasis','End');await expectFont(project,[dark,'13.5px','700']);
  await expectFont(chat,regular);await by('[data-clear=emphasis]').click();
  await group('list');await by('#hex-main').fill('#28796B');
  await expectFont(chat,[green,'13.5px','390']);await expectFont(selected,active);
  await by('#taskTab').click();await by(task).waitFor();
  await expectFont(task,[green,'13.5px','390']);await expectFont(current,active);
  await select('active');await by('#hex-active').fill('#345D9F');
  await expectFont(current,[blue,'13.5px','400']);await by('#sessionTab').click();
  await expectFont(selected,[blue,'13.5px','400']);await expectFont(project,heading);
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
  await expectFont(chat,[edited,'13.5px','390']);
  await home();await range('font','End');await range('density','End');
  await expectFont(chat,[edited,'16px','390']);await expectFont(selected,[blue,'16px','400']);
  await expectFont(project,[dark,'16px','510']);
  await group('list');await by('#hex-main').fill('#345D9F');
  await expectFont(chat,[edited,'16px','390']);await home();
  await group('custom');await range('chat-weight','End');await range('chat-height','Home');
  await expectFont(chat,[edited,'16px','800']);await select('task');await by(task).waitFor();
  await expectFont(task,[blue,'16px','390']);
  assert.equal(await style('#trayRows button.entry','minHeight'),'42px');
  await by('[data-part=chat]').click();await by(chat).waitFor();
  assert.equal(await style('#project-1 .session','minHeight'),'28px');
  assert.equal(await style('#tree .work-project [data-action=toggle]','minHeight'),'42px');
  await by('[data-clear=chat]').click();await expectFont(chat,[blue,'16px','800']);
  await by('#inheritAll').click();await expectFont(chat,[blue,'16px','390']);
  assert.equal(await style('#project-1 .session','minHeight'),'42px');
  await select('project');await range('project-weight','Home');await expectFont(project,[dark,'16px','300']);
  await by('#compareStyles').click();await expectFont(chat,regular);await expectFont(project,heading);
  await by('#compareStyles').click();await expectFont(project,[dark,'16px','300']);
  await home();await group('list');
  for(const end of [false,true]){
    for(const id of ['section','pad','gap','project-gap'])await range(id,end?'End':'Home');
    await align(end?26:12,end?14:4);
    assert.equal(await style('#tree .children','marginBottom'),end?'16px':'0px');
  }
  await home();await group('preview');await select('reference');
  await by('#hex-reference').fill('8A6761');await range('reference-size','End');
  await expectFont('.styleSample span:nth-child(2)',[edited,'18px','400']);
  await by('#resetStyles').click();await expectFont(chat,regular);
  await by('#resetStyles').click();await expectFont(chat,[blue,'16px','390']);
  await p.reload();await by('#stylePanel').waitFor();await by(project).waitFor();
  await expectFont(project,[dark,'16px','300']);await align(26,14);
  await by('#exportStyles').click();
  const data=await by('#downloadStyle').evaluate(el=>JSON.parse(decodeURIComponent(el.href.split(',')[1])));
  assert.equal(Object.keys(data['实际样式']).length,62);
  assert.equal(data['实际样式']['普通会话颜色'],'#345D9F');
  assert.equal(data['共用调整']['主要内容颜色'],'#345D9F');
  assert.deepEqual(data['组件微调'],{'项目名字重':300});
  assert.ok(await by('#styleText').evaluate(el=>el.selectionStart===0&&el.selectionEnd===el.value.length&&el.value.includes('项目名字重')));
  await p.keyboard.press('Escape');await by('#size-font').waitFor();
  await by('#hideStyles').click();await by('#stylePanel').waitFor({state:'hidden'});
  if(width===1270){
    await p.evaluate(()=>{
      sessionStorage.removeItem('work.d25.list-trial.appearance');
      sessionStorage.setItem('work.d24.list-trial.appearance',JSON.stringify({local:{chat:'#28796B',task:'broken'},shared:{pad:20,active:'#2B2C2D'}}));
    });
    await p.reload();await by('#stylePanel').waitFor();await by(project).waitFor();
    await expectFont(chat,regular);
    await group('custom');await by('#restorePrevious').click();await expectFont(chat,[green,'13.5px','390']);
    await expectFont(selected,active);await align(20,9);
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
  console.log('PASS',width,'aligned toolbars, tab geometry, area colors, 4 basics, shared styles, property overrides, inheritance, compare, undo, reload, export payload, stable isolation');
}
(async()=>{
  assert.ok(process.env.WORK_TEST_ROOT&&process.env.WORK_QUIET==='1');
  for(const [width,height] of [[1270,810],[960,650],[320,568]])await withPage(chromium,check,{channel:'chrome',viewport:{width,height}});
})().catch(e=>{console.error(e);process.exitCode=1;});
