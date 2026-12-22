'use strict';
const assert=require('node:assert/strict');
const {join}=require('node:path');
const {pathToFileURL}=require('node:url');
const {chromium}=require('playwright');
const {withPage}=require(join(process.env.WORK_MAIN,'tools/quiet/web.cjs'));
async function check(p){
  const {width,height}=p.viewportSize(), errors=[];
  p.on('pageerror',err=>errors.push(err.stack));
  p.on('console',m=>{if(m.type()==='error')errors.push(m.text());});
  p.on('request',r=>{if(!r.url().startsWith('file:'))errors.push(r.url());});
  p.setDefaultTimeout(6000);
  if(width===960)await p.emulateMedia({reducedMotion:'reduce'});
  await p.goto(pathToFileURL(join(__dirname,'index.html')).href);
  const loc=s=>p.locator(s), click=s=>loc(s).click(), wait=()=>p.waitForTimeout(400);
  const shape=()=>loc('body').getAttribute('data-shape');
  const choose=async sel=>{
    if(await shape()==='dock'&&width<=780&&!await loc('body.drawer').count())await click('#showRail');
    if(!await loc('#layout').isVisible()){await click('#awake');await wait();}
    await click('#layout');await click('#options '+sel);await wait();
  };
  const form=async name=>{await choose('[data-shape='+name+']');assert.equal(await shape(),name);};
  const panelFits=async()=>{
    const r=await loc('#rail').boundingBox();
    assert.ok(r.x>=-1&&r.y>=-1&&r.x+r.width<=width+1&&r.y+r.height<=height+1,JSON.stringify(r));
  };
  const fit=async s=>assert.ok(await loc(s).evaluate(el=>el.scrollWidth<=el.clientWidth+1),s);
  const checkStrip=async()=>{
    const strip=await loc('#switcher').boundingBox();
    const last=await loc('#switcher [role=tab]:visible').last().boundingBox();
    // Curved tab corners deliberately extend into the outer gutters.
    assert.ok(Math.abs(last.x+last.width-strip.x-strip.width)<1.1);
  };
  const sizes=()=>loc('#switcher [role=tab]:visible').evaluateAll(els=>els.map(e=>e.getBoundingClientRect().width));
  const day=n=>click('#brief [data-day="'+n+'"]');
  const read=()=>click('[data-policy=read]');
  const review=()=>click('[data-policy=review]');
  const total=()=>loc('#count').textContent();
  const dismiss=async()=>{
    if(width<1040&&['mini','float'].includes(await shape())){
      await click('#minRail');await wait();assert.equal(await shape(),'face');
    }
  };
  const monthState=()=>loc('.kicker').innerText();
  const close=()=>p.keyboard.press('Escape');
  assert.equal(await loc('.brand').count(),0);
  assert.equal(await total(),'3');
  await fit('header');await fit('#brief');
  await click('#markRead');
  assert.match(await monthState(),/已读/);
  assert.equal(await total(),'3');
  await review();await wait();
  assert.equal(await total(),'5');
  assert.equal(await loc('#shortTasks [data-id^=DB-]').count(),2);
  await panelFits();
  const compactIds=()=>loc('#shortTasks [data-id]').evaluateAll(rows=>rows.map(row=>row.dataset.id));
  const fullIds=()=>loc('#trayRows .lead,#trayRows .queued').evaluateAll(rows=>rows.map(row=>row.dataset.key));
  assert.deepEqual((await compactIds()).slice(0,2),['DB-22','DB-21']);
  await form('float');
  assert.deepEqual(await compactIds(),await fullIds());
  await click('#trayRows [data-key=WK-42] [data-action=first]');
  await form('mini');
  assert.equal((await compactIds())[0],'WK-42');
  assert.deepEqual(await compactIds(),await fullIds());
  await dismiss();await day(21);await click('#judge');await click('[data-do=reject]');
  await p.fill('#comment','补充统计口径');
  await click('#modal [type=submit]');await close();
  assert.match(await monthState(),/进行中/);
  assert.equal(await total(),'4');
  await day(22);await click('#judge');await click('[data-do=accept]');await close();
  assert.match(await monthState(),/已完成/);
  assert.equal(await total(),'3');
  await day(21);await click('#judge');
  assert.match(await monthState(),/待验收.*v2/);
  assert.equal(await total(),'4');
  await read();await wait();
  assert.equal(await total(),'3');
  if(!await loc('#sessionTab').isVisible()){await click('#awake');await wait();}
  await click('#sessionTab');await review();await wait();
  assert.equal(await total(),'4');
  assert.match(await monthState(),/待验收.*v2/);
  await dismiss();await day(22);assert.match(await monthState(),/已完成/);
  await read();await wait();assert.match(await monthState(),/已读/);
  await form('float');await panelFits();
  const start=await loc('#grip').boundingBox(), original=await loc('#rail').boundingBox();
  const delta=original.x<width/3?60:-60;
  await p.mouse.move(start.x+10,start.y+10);await p.mouse.down();
  await p.mouse.move(start.x+10+delta,start.y+32,{steps:10});await p.mouse.up();await wait();
  await panelFits();
  const moved=await loc('#rail').boundingBox();
  assert.ok(Math.abs(moved.x-original.x)>4||Math.abs(moved.y-original.y)>4);
  await form('mini');await panelFits();
  const pair=await sizes();assert.equal(pair.length,2);assert.ok(Math.abs(pair[0]-pair[1])<1);
  await click('#sessionTab');
  assert.equal(await loc('#shortSessions .tinyRow').count(),3);
  await click('[data-scope=project]');
  assert.equal(await loc('#shortSessions .tinyRow').count(),2);
  await click('#taskTab');await click('[data-filter=running]');
  assert.equal(await loc('#shortTasks .tinyRow').count(),3);
  await click('[data-filter=waiting]');
  for(const n of [3,5]){
    await choose('[data-count="'+n+'"]');
    const widths=await sizes();assert.equal(widths.length,n);
    assert.ok(widths[1]>widths[0]);
    assert.ok(widths.every((w,i)=>i===1||Math.abs(w-widths[0])<1));
    await checkStrip();
    await p.hover('#dailyTab');await wait();
    assert.equal(await loc('#tabName.on').innerText(),'每日研究简报');
    await click('#dailyTab');await wait();
    assert.equal(await loc('#dailySheet [data-day]').count(),3);
    await click('#taskTab');
  }
  await click('#doneTab');assert.ok(await loc('#doneSheet button').count()>0);
  await click('#projectsTab');assert.ok(await loc('#projectsSheet button').count()>0);
  await choose('[data-count="2"]');
  await loc('#switcher').evaluate(el=>el.querySelectorAll('button').forEach(b=>b.style.fontSize='28px'));
  await wait();
  assert.equal(await loc('#switcher').getAttribute('data-fit'),'primary');
  await checkStrip();
  await loc('#switcher').evaluate(el=>el.querySelectorAll('button').forEach(b=>b.style.fontSize=''));
  await wait();
  assert.equal(await loc('#switcher').getAttribute('data-fit'),'equal');
  await form('dock');await panelFits();
  if(width<=780)await close();
  await form('line');await panelFits();
  await click('#silence');await wait();assert.equal(await shape(),'face');
  await click('#awake');await wait();assert.equal(await shape(),'float');
  await form('face');
  await loc('#brief').evaluate(el=>el.scrollTop=105);
  const y=await loc('#brief').evaluate(el=>el.scrollTop);
  await click('#batch');await wait();
  assert.equal(await shape(),'line');
  assert.equal(await loc('#arrivals button.tinyRow:visible').count(),0);
  await p.hover('#awake');await p.waitForTimeout(575);
  assert.equal(await loc('#awake').getAttribute('aria-expanded'),'true');
  assert.equal(await loc('#arrivals button.tinyRow:visible').count(),3);
  assert.equal(await total(),'6');
  assert.equal(await loc('#brief').evaluate(el=>el.scrollTop),y);
  await panelFits();
  await click('#viewQueue');await wait();
  assert.equal(await shape(),'float');
  await click('#tasks');await wait();
  assert.ok(await loc('#desk').isVisible());
  assert.equal(await loc('#collection [data-id^=DB-]').count(),0);
  await click('#back');
  assert.ok(await loc('#brief').isVisible());
  assert.deepEqual(errors,[]);
  console.log('PASS',width,height);
}
(async()=>{
  const sizes=[[1360,860],[960,680],[390,740],[320,568]];
  if(process.argv[2])assert.ok(sizes.some(([w])=>w===Number(process.argv[2])));
  for(const [width,height] of sizes){
    if(process.argv[2]&&Number(process.argv[2])!==width)continue;
    await withPage(chromium,check,{channel:'chrome',viewport:{width,height}});
  }
})().catch(e=>{console.error(e);process.exitCode=1;});
