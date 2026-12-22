'use strict';
const assert=require('node:assert/strict');
const fs=require('node:fs');
const {join,resolve}=require('node:path');
const {pathToFileURL,fileURLToPath}=require('node:url');
const {chromium}=require('playwright');
const {withPage}=require(join(process.env.WORK_MAIN,'tools/quiet/web.cjs'));
const source=resolve(__dirname,'../../../../../../d-task/work/prototypes/task');
const url=file=>pathToFileURL(file).href;
const row=id=>'#trayRows [data-key="'+id+'"]';
const button=id=>row(id)+' .rowHost button';
const waitVersion=(p,text)=>p.waitForFunction(t=>document.querySelector('#trialVersion')?.textContent.includes(t),text);
function observe(p) {
  p.setDefaultTimeout(8000);
  const errors=[],files=[];
  p.on('pageerror',err=>errors.push(err.message));
  p.on('request',r=>{
    if(!r.url().startsWith('file:'))errors.push(r.url());
    else files.push(fileURLToPath(r.url()));
  });
  return {errors,files};
}

async function actual(p) {
  const {errors,files}=observe(p);
  const width=p.viewportSize().width;
  if(width===390)await p.emulateMedia({reducedMotion:'reduce'});
  await p.goto(url(join(source,'row.html')));
  const shared=join(source,'task-row.js');
  assert.ok(files.includes(shared));
  const rev=await p.evaluate(()=>window.WorkTaskRow.revision);
  const first=await p.locator('#task42').evaluate(b=>[b.textContent,getComputedStyle(b).fontSize,b.offsetHeight]);
  files.length=0;
  await p.goto(url(join(__dirname,'index.html'))+'?trial=TaskRow');
  await waitVersion(p,rev);
  assert.ok(files.includes(shared));
  await p.hover('#awake');
  await p.waitForFunction(()=>document.body.dataset.shape==='float');
  await p.waitForTimeout(420);
  const lead=p.locator(button('WK-42'));
  assert.deepEqual(await lead.evaluate(b=>[b.textContent,getComputedStyle(b).fontSize,b.offsetHeight]),first);
  assert.equal(await p.locator('#trayRows .rowHost').count(),6);
  assert.equal(await p.locator('#trayRows').evaluate(el=>el.scrollWidth<=el.clientWidth),true);
  await p.selectOption('#trialDensity','always');
  const item=p.locator(button('WK-46'));
  await item.hover();
  assert.equal(await item.getAttribute('data-density'),'always');
  assert.match(await item.getAttribute('aria-label'),/进行中.*OpenCode/);
  await item.click();
  await p.waitForSelector('#modal[open]');
  assert.match(await p.innerText('#modal'),/适配窄窗任务布局/);
  await p.keyboard.press('Escape');
  await p.waitForFunction(()=>document.activeElement.closest('[data-key]')?.dataset.key==='WK-46');
  assert.ok(await item.evaluate(b=>b.matches(':focus')));
  assert.equal(await item.getAttribute('aria-current'),'true');
  assert.equal(await lead.getAttribute('aria-current'),null);
  await p.keyboard.press('Enter');
  await p.waitForSelector('#modal[open]');
  await p.keyboard.press('Escape');
  await p.selectOption('#trialDensity','peek');
  await p.click(row('WK-45')+' [data-action=first]');
  await p.waitForTimeout(300);
  assert.equal(await p.getAttribute('#trayRows .lead','data-key'),'WK-45');
  assert.equal(await item.getAttribute('aria-current'),'true');
  await p.click(row('WK-45')+' [data-action=hold]');
  await p.click(row('WK-45')+' [data-action=restore]');
  await p.click('#simulate');
  await p.hover('#taskTab');
  await p.waitForFunction(()=>document.querySelector('[data-key="WK-46"]')?.classList.contains('queued'));
  assert.match(await item.getAttribute('aria-label'),/待验收/);
  await p.click('#sessionTab');
  await p.click('#taskTab');
  assert.equal(await item.getAttribute('data-density'),'peek');
  assert.deepEqual(errors,[]);
  console.log('PASS shared D1 source, interactions, queue, return',width,rev);
}

// Simulate provider edits in a temporary pair of sibling worktrees only.
async function live(p) {
  const {errors,files}=observe(p);
  const root=fs.mkdtempSync(join(process.env.WORK_TEST_ROOT,'trial-'));
  try {await editFixture(p,root,errors,files);}
  finally {fs.rmSync(root,{recursive:true,force:true});}
}
async function editFixture(p,root,errors,files){
  const dir=join(root,'p0-d-experience/work/engineering/p0/D/workspace');
  const script=join(root,'d-task/work/prototypes/task/task-row.js');
  fs.mkdirSync(dir,{recursive:true});
  fs.mkdirSync(join(script,'..'),{recursive:true});
  for(const name of fs.readdirSync(__dirname).filter(n=>/\.(html|css|js)$/.test(n))){
    fs.copyFileSync(join(__dirname,name),join(dir,name));
  }
  const code=fs.readFileSync(join(source,'task-row.js'),'utf8');
  const write=tail=>fs.writeFileSync(script,code+'\n'+tail);
  await p.goto(url(join(dir,'index.html'))+'?trial=TaskRow');
  await waitVersion(p,'回退');
  assert.equal(await p.locator('#trayRows .openEntry').count(),6);
  const start=p.url();
  await p.hover('#awake');
  await p.waitForFunction(()=>document.body.dataset.shape==='float');
  write("window.WorkTaskRow.revision='Before'");
  await waitVersion(p,'Before');
  const lead=p.locator(button('WK-42'));
  await lead.focus();
  const node=await lead.elementHandle();
  write("window.WorkTaskRow.revision='After';window.WorkTaskRow.css+=' .entry[aria-current] strong{color:rgb(33,44,55)}'");
  await waitVersion(p,'离开后更新');
  assert.ok(await node.evaluate(b=>b.isConnected&&b.matches(':focus')));
  await p.focus('#taskTab');
  await waitVersion(p,'After');
  assert.equal(await lead.locator('strong').evaluate(el=>getComputedStyle(el).color),'rgb(33, 44, 55)');
  assert.equal(p.url(),start);
  // A style-only save without a revision bump also propagates to the open page.
  await lead.hover();
  write("window.WorkTaskRow.revision='After';window.WorkTaskRow.css+=' .entry[aria-current] strong{color:rgb(21,41,61)}'");
  await waitVersion(p,'离开后更新');
  assert.equal(await lead.locator('strong').evaluate(el=>getComputedStyle(el).color),'rgb(33, 44, 55)');
  await p.hover('#taskTab');
  await p.waitForFunction(()=>getComputedStyle(document.querySelector('.rowHost').shadowRoot.querySelector('strong')).color==='rgb(21, 41, 61)');
  write('window.WorkTaskRow.api=99');
  await waitVersion(p,'保留 After');
  assert.ok(await lead.isVisible());
  await p.goto(url(join(dir,'index.html')));
  files.length=0;
  await p.reload();
  assert.equal(await p.locator('#trayRows .openEntry').count(),6);
  assert.ok(!files.some(f=>f===script||f.endsWith('trial.js')));
  assert.equal(await p.locator('#trialVersion').count(),0);
  assert.deepEqual(errors,[]);
  console.log('PASS unavailable → live → focus protected → updated → incompatible → stable isolated');
}

(async()=>{
  assert.equal(process.env.WORK_QUIET,'1');
  assert.ok(process.env.WORK_TEST_ROOT);
  for(const [width,height] of [[1360,860],[390,740],[320,568]]){
    await withPage(chromium,actual,{channel:'chrome',viewport:{width,height}});
  }
  await withPage(chromium,live,{channel:'chrome',viewport:{width:1200,height:800}});
})().catch(e=>{console.error(e);process.exitCode=1;});
