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
  const group=id=>by('[data-group="'+id+'"]').click();
  const font=async s=>by(s).evaluate(el=>{
    const css=getComputedStyle(el);return [css.color,css.fontSize,css.fontWeight];
  });
  const range=async(id,key)=>by('#size-'+id).press(key);
  const change=async (id,color,size,weight)=>{
    await by('#hex-'+id).fill(color);
    await range(id+'-size',size);await range(id+'-weight',weight);
  };
  const normal='rgb(96, 102, 107)',dark='rgb(73, 77, 81)',edited='rgb(138, 103, 97)';
  const green='rgb(40, 121, 107)',blue='rgb(52, 93, 159)';
  const regular=[normal,'13.5px','400'],active=[dark,'13.5px','530'];
  const expectFont=async(s,values)=>assert.deepEqual(await font(s),values,s);
  await expectFont(chat,regular);await expectFont(selected,active);await expectFont(project,[dark,'13.5px','500']);
  await change('project','#28796B','End','Home');
  await expectFont(project,[green,'18px','300']);await expectFont(chat,regular);await expectFont(selected,active);
  await change('selected','#345D9F','Home','End');
  await expectFont(selected,[blue,'10px','800']);await expectFont(chat,regular);
  await change('chat','8a6761','End','End');
  await expectFont(chat,[edited,'18px','800']);await expectFont(project,[green,'18px','300']);
  await expectFont(selected,[blue,'10px','800']);
  await by('#hex-chat').fill('#xx');assert.equal(await by('#hex-chat').getAttribute('aria-invalid'),'true');
  await by('#hex-chat').press('Enter');assert.equal(await by('#hex-chat').inputValue(),'#8A6761');
  const slider=by('[data-field=chat] input[type=range]');
  await slider.press('Home');assert.equal(await style(chat,'color'),'rgb(0, 0, 0)');
  await slider.press('End');assert.equal(await style(chat,'color'),'rgb(255, 255, 255)');
  await by('[data-field=chat] input[type=color]').evaluate(el=>{
    el.value='#8a6761';el.dispatchEvent(new Event('input',{bubbles:true}));
  });
  await by('#compareStyles').click();await expectFont(chat,regular);await expectFont(selected,active);
  await by('#compareStyles').click();await expectFont(chat,[edited,'18px','800']);
  await group('tasks');await by(task).waitFor();
  await expectFont(task,regular);await expectFont(current,active);
  await change('current','#28796B','End','Home');await expectFont(task,regular);
  await change('task','#345D9F','Home','End');
  await expectFont(current,[green,'18px','300']);await expectFont(task,[blue,'10px','800']);
  await by('#sessionTab').click();await by('#hex-chat').waitFor();
  await expectFont(chat,[edited,'18px','800']);await expectFont(selected,[blue,'10px','800']);
  await group('shared');
  const heading='#tree .disclosure',time='#project-1 .session small',nav='#sessionSheet nav button';
  await expectFont(heading,['rgb(143, 147, 151)','12px','480']);
  await expectFont(time,['rgb(140, 144, 148)','11.5px','400']);
  await change('muted','#28796B','End','Home');await change('nav','#345D9F','End','End');
  await change('faint','#8A6761','Home','Home');
  await expectFont(heading,[green,'18px','300']);await expectFont(nav,[blue,'18px','800']);
  await expectFont(time,[edited,'10px','300']);
  await group('preview');
  assert.equal(await by('#hex-ref').inputValue(),'#41658D');
  assert.equal(await by('#hex-link').inputValue(),'#1B3933');
  for(const [id,selector] of Object.entries({text:'p',strong:'strong',status:'span',link:'span:last-child',ref:'span:nth-child(2)'})){
    await change(id,'#8A6761','End','Home');
    await expectFont('.styleSample '+selector,[edited,'18px','300']);
  }
  await expectFont('.styleSample time',[edited,'10px','300']);
  await expectFont(heading,[green,'18px','300']);
  await group('spacing');
  assert.equal(await style('#tree .children','marginBottom'),'3px');
  assert.equal(await style('#tree .listSection','paddingTop'),'6px');
  await range('project-height','End');await range('project-gap','End');
  assert.equal(await style('#tree .children','marginBottom'),'16px');
  assert.equal(await style('#tree .work-project [data-action=toggle]','minHeight'),'42px');
  assert.equal(await style('#project-1 .session','minHeight'),'31px');
  for(const end of [false,true]){
    for(const id of ['chat-height','section','pad','gap','nav-height'])await range(id,end?'End':'Home');
    await align(end?26:12,end?14:4);
    assert.equal(await style('#project-1 .session','minHeight'),end?'42px':'28px');
  }
  await by('#taskTab').click();await by(task).waitFor();
  assert.equal(await style('#trayRows button.entry','minHeight'),'31px');
  await range('task-height','Home');assert.equal(await style('#trayRows button.entry','minHeight'),'28px');
  await by('#resetStyles').click();await expectFont(task,regular);
  await by('#resetStyles').click();await expectFont(task,[blue,'10px','800']);
  await p.reload();await by('#stylePanel').waitFor();await by(project).waitFor();
  await expectFont(chat,[edited,'18px','800']);await align(26,14);
  await by('#exportStyles').click();
  const data=await by('#downloadStyle').evaluate(el=>JSON.parse(decodeURIComponent(el.href.split(',')[1])));
  assert.equal(Object.keys(data).length,47);assert.equal(data['普通会话颜色'],'#8A6761');
  assert.equal(data['项目名字号'],'18px');assert.equal(data['选中会话字重'],800);
  assert.equal(data['任务行高'],'28px');assert.equal(data['会话行高'],'42px');
  assert.ok(await by('#styleText').evaluate(el=>el.selectionStart===0&&el.selectionEnd===el.value.length&&el.value.split('\n').length===47));
  await p.keyboard.press('Escape');await by('#hex-chat').waitFor();
  await by('#hideStyles').click();await by('#stylePanel').waitFor({state:'hidden'});
  await go('trial.html');await by('#tuneStyle').waitFor({state:'attached'});
  assert.ok(await by('#stylePanel').isHidden());
  if(width>780){
    await by('#tuneStyle').click();await by('#stylePanel').waitFor();
    await by('#styleInputs input[type=text]:visible').press('Escape');assert.ok(await by('#stylePanel').isHidden());
  }
  await go('index.html');assert.equal(await p.locator('#tuneStyle,#stylePanel').count(),0);
  assert.deepEqual(errors,[]);
  console.log('PASS',width,'alignment, tabs, 13 independent text roles, 8 spacing controls, compare, undo, reload, export payload, stable isolation');
}
(async()=>{
  assert.ok(process.env.WORK_TEST_ROOT&&process.env.WORK_QUIET==='1');
  for(const [width,height] of [[1270,810],[960,650],[320,568]])await withPage(chromium,check,{channel:'chrome',viewport:{width,height}});
})().catch(e=>{console.error(e);process.exitCode=1;});
