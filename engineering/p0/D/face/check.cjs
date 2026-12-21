const assert = require('node:assert/strict');
const path = require('node:path');
const {pathToFileURL} = require('node:url');
const {chromium} = require('playwright');
const {withPage} = require(path.join(process.env.WORK_MAIN || path.resolve(__dirname, '../../../..'), 'tools/quiet/web.cjs'));

async function check(page, width) {
  const errors = [];
  page.on('pageerror', e => errors.push(e.message));
  page.on('request', r => { if (!r.url().startsWith('file:')) errors.push(r.url()); });
  page.setDefaultTimeout(3500);
  await page.clock.install();
  await page.goto(pathToFileURL(path.join(__dirname,'index.html')).href);
  const at = s => page.locator(s);
  const click = s => at(s).click();
  const press = k => page.keyboard.press(k);
  const state = async name => {
    if (name === 'hint' || name === 'progress') await page.clock.runFor(1250);
    await page.waitForSelector('#companion[data-state="'+name+'"]');
  };
  const shot = async label => {
    await page.waitForTimeout(500);
    const rect = await at('#companion').boundingBox();
    assert(rect.x >= 0 && rect.y >= 0 && rect.x + rect.width <= width + 1);
    assert(rect.y + rect.height <= page.viewportSize().height + 1);
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    if (process.env.SHOTS) await page.screenshot({path:path.join(process.env.TMPDIR,label+width+'.png')});
  };
  await state('hint');
  await shot('hint');
  await click('#hint');
  await state('card');
  await shot('card');
  await click('#respond');
  await state('write');
  await at('#message').fill('把帆船移到左边');
  await press('ArrowLeft');
  await press('Shift+ArrowLeft');
  await shot('write');
  await press('Escape');
  await state('face');
  await shot('face');
  await click('#eyes');
  assert.deepEqual(await at('#message').evaluate(t=>[t.selectionStart,t.selectionEnd,t.value]),[5,6,'把帆船移到左边']);
  await press('Control+Enter');
  await state('receipt');
  await press('Escape');
  await click('[data-sample=run]');
  await state('progress');
  await shot('progress');
  await click('#eyes');
  await state('card');
  await click('#later');
  await state('face');
  await click('[data-sample=chat]');
  await state('hint');
  await click('#hint');
  await click('#respond');
  assert.equal(await at('#message').inputValue(),'');
  await press('Escape');
  const note = at('#note');
  await click('[data-sample=art]');
  await note.focus();
  await note.evaluate(t => t.setSelectionRange(3,7,'backward'));
  const notePoint = () => note.evaluate(t => [
    document.activeElement === t, t.value,t.selectionStart,t.selectionEnd,t.selectionDirection,scrollY
  ]);
  const original = await notePoint();
  await state('hint');
  assert.deepEqual(await notePoint(),original);
  await click('#hint');
  await click('#respond');
  await press('Escape');
  assert.deepEqual(await notePoint(),original);

  await at('article p').first().evaluate(p => {
    document.activeElement.blur();
    p.scrollIntoView({block:'center'});
    getSelection().setBaseAndExtent(p.firstChild,0,p.firstChild,9);
  });
  const selection = () => page.evaluate(() => [getSelection().toString(),scrollY]);
  const anchor = await selection();
  await press('/');
  assert.equal(await at('#quote').innerText(),anchor[0]);
  await at('#message').fill('解释这句话');
  await press('Escape');
  assert.deepEqual(await selection(),anchor);

  await click('#quiet');
  await click('[data-sample=chat]');
  await page.clock.runFor(1300);
  await state('face');
  assert.equal(await at('#companion').getAttribute('data-unread'),'true');
  await click('#quiet');
  await click('#play');
  await state('hint');
  await click('#hint');
  await page.clock.runFor(5000);
  await state('card');
  assert.equal(await at('#play').innerText(),'演示动效');
  await press('Escape');
  await page.emulateMedia({reducedMotion:'reduce'});
  assert.equal(await at('#companion').evaluate(e=>getComputedStyle(e).transitionDuration),'0s');
  assert.deepEqual(errors,[]);
  console.log(width,'OK');
}
(async () => {
  for (const [width,height] of [[1440,900],[1024,710],[390,760],[320,568]]) {
    await withPage(chromium, page => check(page,width), {channel:'chrome',viewport:{width,height}});
  }
})().catch(e=>{console.error(e);process.exitCode=1;});
