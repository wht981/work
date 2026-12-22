'use strict';
const assert=require('node:assert/strict');
const {join}=require('node:path');
const {pathToFileURL}=require('node:url');
const {chromium}=require('playwright');
const {withPage}=require(join(process.env.WORK_MAIN,'tools/quiet/web.cjs'));

async function check(p){
  const {width,height}=p.viewportSize(), errors=[];
  p.on('pageerror',err=>errors.push(err.stack));
  p.on('request',r=>{if(!r.url().startsWith('file:'))errors.push(r.url());});
  p.setDefaultTimeout(4000);
  if(width===960)await p.emulateMedia({reducedMotion:'reduce'});
  await p.goto(pathToFileURL(join(__dirname,'index.html')).href);
  const loc=s=>p.locator(s), wait=ms=>p.waitForTimeout(ms);
  const rest=()=>loc('body').getAttribute('data-shape');
  const box=()=>loc('#rail').boundingBox();
  const face=()=>loc('#awake .face').boundingBox();
  const expanded=()=>loc('#awake').getAttribute('aria-expanded');
  const leave=()=>p.mouse.move(width/2,height/2);
  const rows=loc('#arrivals .tinyRow');
  const position=()=>loc('#brief').evaluate(el=>el.scrollTop);
  await wait(400);
  assert.equal(await rest(),'face');
  const anchor=await face();
  const identity=await loc('#awake .face').elementHandle();
  await loc('#brief').evaluate(el=>el.scrollTop=142);
  const before=await position();
  await p.click('#batch');
  await wait(420);
  assert.equal(await rest(),'line');
  assert.equal(await expanded(),'false');
  assert.equal(await loc('#awake span').innerText(),'3 项新交付');
  assert.deepEqual(await face(),anchor);
  assert.equal(await rows.count(),3);
  assert.equal(await rows.first().isVisible(),false);
  const line=await box();
  assert.ok(line.width>100&&line.width<200&&line.height===48);
  await p.hover('#awake');
  await wait(550);
  assert.equal(await expanded(),'true');
  assert.deepEqual(await face(),anchor);
  assert.ok(await identity.evaluate(el=>el===document.querySelector('#awake .face')));
  assert.ok(await loc('#batch').evaluate(el=>el===document.activeElement));
  const open=await box();
  assert.ok(open.width>line.width&&open.height>line.height&&open.x>=0&&open.y>=0&&
    open.width+open.x<=width&&open.height+open.y<=height);
  for(const row of await rows.all()){
    await row.hover();
    assert.ok(await row.evaluate(el=>el.getBoundingClientRect().bottom<=el.closest('aside').getBoundingClientRect().bottom));
  }
  await leave();await wait(65);await rows.first().hover();
  await wait(270);assert.equal(await expanded(),'true');
  await leave();await wait(680);
  assert.equal(await rest(),'line');assert.equal(await expanded(),'false');
  assert.deepEqual(await box(),line);
  await wait(1450);assert.equal(await rest(),'face');assert.deepEqual(await face(),anchor);
  assert.equal(await position(),before);
  // A pass across the face should never start a width transition.
  await p.mouse.move(anchor.x+15,anchor.y+16);await wait(30);await leave();await wait(410);
  assert.equal(await rest(),'face');assert.deepEqual(await face(),anchor);
  const dx=anchor.x>width/2?-55:55;
  await p.mouse.move(anchor.x+15,anchor.y+16);await p.mouse.down();
  await p.mouse.move(anchor.x+15+dx,anchor.y+16,{steps:8});await p.mouse.up();await wait(440);
  assert.equal(await rest(),'face');
  assert.equal((await face()).x,anchor.x+dx);
  await leave();await p.hover('#awake');await wait(820);
  assert.equal(await expanded(),'true');
  await p.keyboard.press('Escape');await wait(420);
  assert.equal(await rest(),'face');
  await leave();await loc('#awake').focus();await p.keyboard.press('Enter');await wait(440);
  assert.ok(await rows.first().evaluate(el=>el===document.activeElement));
  // Leave the detail open long enough for the preview behind it to fold.
  await p.keyboard.press('Tab');
  const source=await rows.nth(1).getAttribute('data-id');
  await p.keyboard.press('Enter');await loc('#modal').waitFor();await wait(2030);
  assert.equal(await rest(),'face');
  await p.keyboard.press('Escape');await wait(420);
  assert.equal(await expanded(),'true');
  assert.equal(await p.evaluate(()=>document.activeElement.dataset.id),source);
  assert.equal(await position(),before);
  await p.keyboard.press('Escape');await wait(410);
  assert.ok(await loc('#awake').evaluate(el=>el===document.activeElement));
  await p.keyboard.press('Enter');await wait(440);
  await rows.first().click();await loc('#modal').waitFor();
  await p.click('#modal [data-do=accept]');await p.keyboard.press('Escape');
  await leave();await wait(700);
  assert.equal(await rows.count(),2);
  assert.equal(await position(),before);
  await loc('#awake').focus();await p.keyboard.press('Enter');await wait(450);
  assert.equal(await expanded(),'true');
  assert.equal(await loc('#awake span').innerText(),'2 项新交付');
  await p.click('#viewQueue');
  assert.equal(await rest(),'float');
  assert.equal(await loc('#trayRows .lead,#trayRows .queued').count(),5);
  assert.deepEqual(errors,[]);
  console.log('PASS presence',width,height);
}

(async()=>{
  for(const [width,height] of [[1360,860],[960,680],[390,740],[320,568]]){
    await withPage(chromium,check,{channel:'chrome',viewport:{width,height}});
  }
})().catch(e=>{console.error(e);process.exitCode=1;});
