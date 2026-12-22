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
  await align(18,8);
  for(const id of ['#sessionTab','#taskTab']){
    assert.deepEqual(await by(id).evaluate(el=>['::before','::after'].map(p=>getComputedStyle(el,p).content)),['none','none']);
  }
  const normal='rgb(98, 104, 109)',edited='rgb(138, 103, 97)';
  assert.equal(await style(chat,'color'),normal);
  for(const [id,s] of Object.entries({text:'p',strong:'strong',muted:'span',faint:'time',link:'span:last-child',ref:'span:nth-child(2)'})){
    await by('#hex-'+id).fill('8A6761');
    assert.equal(await style('.styleSample '+s,'color'),edited);
  }
  assert.equal(await style(chat,'color'),edited);
  await by('#hex-text').fill('#xx');
  assert.equal(await by('#hex-text').getAttribute('aria-invalid'),'true');
  await by('#hex-text').press('Enter');
  assert.equal(await by('#hex-text').inputValue(),'#8A6761');
  const slider=by('[data-field=text] input[type=range]');
  await slider.press('Home');assert.equal(await style(chat,'color'),'rgb(0, 0, 0)');
  await slider.press('End');assert.equal(await style(chat,'color'),'rgb(255, 255, 255)');
  await by('[data-field=text] input[type=color]').evaluate(el=>{
    el.value='#8a6761';el.dispatchEvent(new Event('input',{bubbles:true}));
  });
  for(const end of [false,true]){
    for(const id of ['font','meta','height','pad','section','gap'])await by('#size-'+id).press(end?'End':'Home');
    await align(end?26:12,end?14:4);
    assert.equal(await style(chat,'fontSize'),end?'16px':'12px');
    assert.equal(await style(project,'fontSize'),end?'16px':'12px');
    assert.equal(await style('#project-1 .session','minHeight'),end?'42px':'28px');
  }
  await by('#taskTab').click();await by(task).waitFor();
  assert.equal(await style(task,'color'),edited);
  assert.equal(await style(task,'fontSize'),'16px');
  await by('#compareStyles').click();assert.equal(await style(task,'color'),normal);
  await by('#compareStyles').click();assert.equal(await style(task,'color'),edited);
  await by('#resetStyles').click();assert.equal(await style(task,'fontSize'),'13.5px');
  await by('#resetStyles').click();assert.equal(await style(task,'fontSize'),'16px');
  await p.reload();await by('#stylePanel').waitFor();await by(project).waitFor();
  assert.equal(await style(chat,'color'),edited);await align(26,14);
  await by('#exportStyles').click();
  const data=await by('#downloadStyle').evaluate(el=>JSON.parse(decodeURIComponent(el.href.split(',')[1])));
  assert.equal(Object.keys(data).length,12);assert.equal(data['普通行与摘要'],'#8A6761');
  assert.equal(data['正文大小'],'16px');
  assert.ok(await by('#styleText').evaluate(el=>el.selectionStart===0&&el.selectionEnd===el.value.length&&el.value.split('\n').length===12));
  await p.keyboard.press('Escape');await by('#hex-text').waitFor();
  await by('#hideStyles').click();await by('#stylePanel').waitFor({state:'hidden'});
  await go('trial.html');await by('#tuneStyle').waitFor({state:'attached'});
  assert.ok(await by('#stylePanel').isHidden());
  if(width>780){
    await by('#tuneStyle').click();await by('#stylePanel').waitFor();
    await by('#hex-text').press('Escape');assert.ok(await by('#stylePanel').isHidden());
  }
  await go('index.html');assert.equal(await p.locator('#tuneStyle,#stylePanel').count(),0);
  assert.deepEqual(errors,[]);
  console.log('PASS',width,'alignment, tabs, six colors, both rows, ranges, compare, undo, reload, export payload, stable isolation');
}
(async()=>{
  assert.ok(process.env.WORK_TEST_ROOT&&process.env.WORK_QUIET==='1');
  for(const [width,height] of [[1270,810],[960,650],[320,568]])await withPage(chromium,check,{channel:'chrome',viewport:{width,height}});
})().catch(e=>{console.error(e);process.exitCode=1;});
