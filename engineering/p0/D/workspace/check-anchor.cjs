'use strict';
const assert=require('node:assert/strict');
const {join}=require('node:path');
const {pathToFileURL}=require('node:url');
const {chromium}=require('playwright');
const {withPage}=require(join(process.env.WORK_MAIN,'tools/quiet/web.cjs'));
async function check(p){
  const {width,height}=p.viewportSize(),errors=[];
  p.setDefaultTimeout(4000);
  p.on('pageerror',e=>errors.push(e.stack));
  p.on('request',r=>{if(!r.url().startsWith('file:'))errors.push(r.url());});
  if(width===960)await p.emulateMedia({reducedMotion:'reduce'});
  await p.goto(pathToFileURL(join(__dirname,'index.html')).href);
  const face=p.locator('#awake .face'),wait=ms=>p.waitForTimeout(ms);
  const node=await face.elementHandle(),btn=p.locator('#awake');
  const state=()=>p.locator('body').getAttribute('data-shape');
  const outside=async()=>{
    await p.mouse.move(width/2,4);
    // The delayed close finishes on an animation frame, not a fixed wall-clock tick.
    await p.waitForSelector('body[data-shape=face]',{timeout:1400});
  };
  const data=()=>p.locator('#brief').evaluate(el=>[el.scrollTop,el===document.activeElement]);
  const same=async anchor=>{
    assert.ok(await node.evaluate(el=>el===document.querySelector('#awake .face')));
    assert.deepEqual(await face.boundingBox(),anchor);
    assert.equal(await p.locator('#rail .face:visible').count(),1);
  };
  const drag=async(x,y)=>{
    const r=await face.boundingBox();
    await p.mouse.move(r.x+16,r.y+16);await p.mouse.down();
    await p.mouse.move(x,y,{steps:15});await p.mouse.up();await wait(480);
    assert.equal(await state(),'face');
    await outside();
  };
  await wait(400);
  await p.locator('#brief').evaluate(el=>{el.focus();el.scrollTop=84;});
  const before=await data();
  assert.equal(await p.locator('#edge').count(),0);
  const initial=await face.boundingBox();
  await face.hover();await wait(550);
  assert.equal(await state(),'float');await same(initial);
  assert.deepEqual(await data(),before);
  await outside();assert.equal(await state(),'face');await same(initial);
  for(const right of [true,false]){
    await drag(right?width-10:10,right?height-70:95);
    const here=await face.boundingBox();
    assert.equal(await p.locator('body').getAttribute('data-side'),right?'right':'left');
    await p.mouse.move(right?2:width-2,height/2);await wait(450);
    assert.equal(await state(),'face');
    await face.hover();await wait(585);
    assert.equal(await state(),'float');await same(here);
    assert.ok(await p.locator('#tray [data-do=newJob]').isVisible());
    if(process.env.WORK_ARTIFACTS)await p.screenshot({path:join(process.env.WORK_ARTIFACTS,(right?'right':'left')+width+'.png')});
    await p.hover('#taskTab');await wait(305);assert.equal(await state(),'float');
    await outside();await same(here);assert.equal(await state(),'face');
  }
  await btn.focus();await p.keyboard.press('Enter');await wait(350);
  assert.equal(await p.evaluate(()=>document.activeElement.id),'taskTab');
  await p.keyboard.press('ArrowLeft');await p.keyboard.press('Escape');await wait(390);
  assert.equal(await state(),'face');assert.deepEqual(await data(),before);
  await face.hover();await wait(600);
  assert.ok(await p.locator('#sessionSheet nav').isVisible());
  await drag(width-12,102);
  assert.equal(await p.locator('body').getAttribute('data-side'),'right');
  await face.hover();await wait(540);assert.equal(await state(),'float');
  await outside();assert.equal(await state(),'face');
  assert.deepEqual(errors,[]);
  console.log('PASS face anchor',width,height);
}
(async()=>{
  for(const [width,height] of [[1360,860],[960,680],[390,740],[320,568]]){
    await withPage(chromium,check,{channel:'chrome',viewport:{width,height}});
  }
})().catch(e=>{console.error(e);process.exitCode=1});
