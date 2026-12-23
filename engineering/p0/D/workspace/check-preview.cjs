'use strict';
const assert=require('node:assert/strict');
const {join}=require('node:path');
const {pathToFileURL}=require('node:url');
const {chromium}=require('playwright');
const {withPage}=require(join(process.env.WORK_MAIN,'tools/quiet/web.cjs'));

async function check(p){
  const {width,height}=p.viewportSize(),errors=[];
  p.on('pageerror',e=>errors.push(e.stack));
  p.on('request',r=>{if(!r.url().startsWith('file:'))errors.push(r.url());});
  p.setDefaultTimeout(3500);
  const by=s=>p.locator(s), click=s=>by(s).first().click(), escape=()=>p.keyboard.press('Escape');
  const card=by('#rowPreview'),options=by('#projectOptions'),header=by('#tree [data-id="projects"]');
  const enter=async(row,title)=>{
    await by(row).hover();
    await card.locator('#previewTitle').filter({hasText:title}).waitFor({state:'visible'});
    await card.evaluate(el=>Promise.all(el.getAnimations().map(a=>a.finished)));
    const bounds=await card.boundingBox();
    assert.ok(bounds.x>=0&&bounds.x+bounds.width<=width&&bounds.y>=0&&bounds.y+bounds.height<=height);
    assert.ok(await card.evaluate(el=>el.scrollWidth<=el.clientWidth));
  };
  const cross=async(action,title)=>{
    const r=await card.locator(action).first().boundingBox();
    await p.mouse.move(r.x+r.width/2,r.y+r.height/2,{steps:24});
    if(title==='输入框与快捷键'){
      // The editor changes height and restores scroll without moving the list.
      await p.locator('#draft').evaluate(el=>{
        el.value='正在整理的文字\n'.repeat(90);
        el.dispatchEvent(new Event('input',{bubbles:true}));
        el.scrollTop=50;
      });
    }
    await p.waitForTimeout(330);
    assert.equal(await card.locator('#previewTitle').innerText(),title);
    assert.ok(await card.isVisible());
    await p.mouse.click(r.x+r.width/2,r.y+r.height/2);
    await card.waitFor({state:'hidden'});
  };
  await p.goto(pathToFileURL(join(__dirname,'trial.html')).href);
  await by('.changeRequirement').waitFor();
  const drawer=async()=>{if(width<781&&!await by('body.drawer').count())await click('#showRail');};
  await drawer();await click('#sessionTab');await by('.work-project').first().waitFor();
  const tools=by('[data-do=projectOptions]');
  const alpha=()=>tools.evaluate(el=>getComputedStyle(el).opacity);
  assert.equal(await alpha(),'0');
  await header.hover();await tools.evaluate(el=>Promise.all(el.getAnimations().map(a=>a.finished)));
  assert.equal(await alpha(),'1');
  assert.equal(await header.evaluate(el=>getComputedStyle(el).backgroundColor),'rgba(0, 0, 0, 0)');
  await tools.click();await tools.click();assert.ok(await options.isHidden());
  await tools.click();await click('[data-do=projectSetting][data-id=sort]');
  assert.notEqual(await by('.projectHost').first().getAttribute('data-id'),'1');
  await header.hover();await tools.click();await click('[data-do=projectSetting][data-id=sort]');
  await header.hover();await tools.click();await click('[data-do=projectSetting][data-id=collapse]');
  assert.equal(await by('.children:visible').count(),0);
  await header.hover();await tools.click();await click('[data-do=projectSetting][data-id=expand]');
  assert.equal(await by('.children:visible').count(),6);
  await header.hover();await tools.click();await click('[data-do=projectSetting][data-id=time]');
  assert.equal(await by('#project-1 .session small').first().textContent(),'');
  await header.hover();await tools.click();await escape();
  assert.ok(await options.isHidden());
  await enter('#project-2 [data-chat="8"] .session','移动端导航');
  assert.equal(await card.locator('.references').count(),0);
  if(width>800){
    const first=by('#project-1 [data-chat="1"] .session');
    await first.hover({position:{x:18,y:15}});
    await by('#previewTitle').filter({hasText:'交互体验与协调'}).waitFor();
    await card.evaluate(el=>Promise.all(el.getAnimations().map(a=>a.finished)));
    const a=await first.boundingBox(),target=await card.locator('.relatedLink').boundingBox();
    for(let i=1;i<=32;i++){
      await p.mouse.move(a.x+18+(target.x+19-a.x-18)*i/32,a.y+15+(target.y+10-a.y-15)*i/32);
      await p.waitForTimeout(25);
    }
    assert.equal(await by('#previewTitle').innerText(),'交互体验与协调');
    assert.ok(await card.isVisible());
    await p.hover('#sessionTab');await card.waitFor({state:'hidden'});
  }
  const atlas='#project-2 [data-chat="7"] .session';
  await enter(atlas,'搜索页与筛选条件');
  assert.match(await card.innerText(),/Atlas/);
  assert.equal(await card.locator('[aria-label=OpenCode],[aria-label=Qwen3]').count(),2);
  assert.match(await card.locator('.references').innerText(),/#37/);
  assert.equal(await by(atlas+' > svg').count(),0);
  await cross('.jumpLink','搜索页与筛选条件');assert.match(await by('#title').innerText(),/搜索页与筛选条件/);
  await drawer();await click('#taskTab');
  const task='#trayRows [data-key="WK-42"] button.entry';
  await enter(task,'确定输入框的回车行为');
  assert.equal(await by('.change:popover-open').count(),0);
  assert.equal(await card.locator('.pair').count(),2);
  await cross('.ref','确定输入框的回车行为');
  assert.match(await by('#modal').innerText(),/GitHub · #128[\s\S]+本地模拟[\s\S]+确定输入框的回车行为/);
  await escape();await drawer();
  await enter(task,'确定输入框的回车行为');await cross('.relatedLink','确定输入框的回车行为');
  assert.match(await by('#modal').innerText(),/关联会话 · 3/);
  await escape();await drawer();
  await enter(task,'确定输入框的回车行为');await cross('.jumpLink','确定输入框的回车行为');
  assert.match(await by('#modal').innerText(),/WK-42/);await escape();
  await drawer();await click('#sessionTab');
  await enter('#project-1 [data-chat="2"] .session','输入框与快捷键');
  await cross('.relatedLink','输入框与快捷键');
  assert.match(await by('#modal').innerText(),/关联任务 · 3/);
  assert.deepEqual(errors,[]);
  console.log('PASS',width,'project settings, icons, crossing, links, issue, details, file only');
}
(async()=>{
  assert.ok(process.env.WORK_TEST_ROOT&&process.env.WORK_QUIET==='1');
  for(const [width,height] of [[1240,820],[320,568]])await withPage(chromium,check,{channel:'chrome',viewport:{width,height}});
})().catch(e=>{console.error(e);process.exitCode=1;});
