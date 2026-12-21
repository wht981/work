// Run with Playwright on the module path and a locally installed Chrome.
const { chromium } = require('playwright');
const assert = require('node:assert/strict');
const { pathToFileURL } = require('node:url');
const path = require('node:path');

async function test(browser, width, height) {
  const page = await browser.newPage({ viewport: { width, height } });
  page.setDefaultTimeout(3000);
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  page.on('request', r => { if (!r.url().startsWith('file:')) errors.push(r.url()); });
  await page.goto(pathToFileURL(path.resolve(__dirname, 'index.html')).href);
  const key = k => page.keyboard.press(k);
  const click = name => page.getByRole('button', {name, exact:true}).click();
  const draft = page.locator('#draft');
  const snapshot = () => draft.evaluate(d => [
    d.value, d.selectionStart, d.selectionEnd, d.selectionDirection, d.scrollTop,
    document.activeElement === d
  ]);
  const fits = async () => assert.deepEqual(await page.evaluate(() =>
    [...document.querySelectorAll('body,main,section,aside,article,dialog,.scroll,.actions')]
      .filter(el => el.scrollWidth > el.clientWidth + 1).map(el => el.id || el.className)), []);
  const shot = async name => {
    await fits();
    if (process.env.SHOTS) await page.screenshot({path: path.join(process.env.TMPDIR, name+width+'.png')});
  };
  await shot('start');
  await draft.focus();
  await key('ArrowLeft');
  await page.keyboard.insertText('同一件事');
  await key('Shift+ArrowLeft');
  await key('Shift+ArrowLeft');
  const before = await snapshot();
  await key('Alt+Enter');
  assert.equal(await page.evaluate(() => document.activeElement.id), 'back');
  await key('Tab');
  await key('Enter');
  assert.match(await page.locator('#detail').innerText(), /历史版本/);
  await click('C 当前');
  await click('查看差异');
  await shot('diff');
  await click('提修改意见');
  await page.locator('#comment').fill('补测候选词');
  await click('记录意见');
  await key('Escape');
  assert.deepEqual(await snapshot(), before);
  await page.keyboard.insertText('选择');
  assert.equal((await snapshot())[0], before[0].slice(0,before[1])+'选择'+before[0].slice(before[2]));
  await click('集中验收');
  await shot('hub');
  const detail = () => page.locator('#detail').innerText();
  assert.match(await detail(), /补测候选词/);
  await page.locator('[data-report="1"]').click();
  await click('采纳建议');
  await click('B 旧版');
  assert.match(await detail(), /迟到.*通过/);
  assert.match(await detail(), /C 版已采纳/);
  assert.equal(await page.getByText('采纳建议',{exact:true}).count(),0);
  await click('C 当前');
  assert.match(await detail(), /C 版已采纳/);
  assert.match(await detail(), /自动测试未到/);
  await page.locator('#queue [data-item="1"]').click();
  await click('暂缓');
  await click('草稿旁验收');
  assert.match(await detail(), /已暂缓/);
  await page.locator('#others [data-item="2"]').click();
  assert.match(await detail(), /断线/);
  await page.locator('#others [data-item="3"]').click();
  assert.match(await detail(), /运行中/);
  await key('Escape');
  await draft.fill('草稿\n'.repeat(100));
  await draft.evaluate(el => { el.setSelectionRange(220,220); el.scrollTop = 2200; });
  const long = await snapshot();
  await key('Alt+Enter');
  await key('Escape');
  assert.deepEqual(await snapshot(), long);
  await page.reload();
  await key('Alt+Enter');
  await click('退回');
  await click('确认退回');
  assert.match(await detail(), /已退回/);
  await page.locator('[data-report="1"]').click();
  await click('暂缓');
  await shot('later');
  assert.match(await detail(), /已暂缓/);
  await click('恢复处理');
  await click('提修改意见');
  await page.locator('#comment').fill('   ');
  await click('记录意见');
  assert.equal(await page.locator('#feedback').isVisible(),true);
  await key('Escape');
  assert.equal(await page.locator('#feedback').isVisible(),false);
  assert.match(await detail(), /待决定/);
  await key('Escape');
  assert.equal((await snapshot())[5],true);

  // Keyboard-only round trip, including a simulated candidate composition.
  await page.reload();
  const cdp = await page.context().newCDPSession(page);
  const initial = await snapshot();
  const mode = () => page.evaluate(() => document.body.dataset.layout);
  const prior = await mode();
  await cdp.send('Input.imeSetComposition',{text:'选词',selectionStart:2,selectionEnd:2});
  await key('Escape');
  assert.equal(await mode(),prior);
  await cdp.send('Input.insertText',{text:'选词'});
  const composed = await snapshot();
  assert.equal(composed[0],initial[0]+'选词');
  await key('Alt+Enter');
  for (let i=0; i<12; i++) {
    if (await page.evaluate(() => document.activeElement.dataset.action === 'accept')) break;
    await key('Tab');
  }
  await key('Enter');
  assert.match(await detail(), /C 版已采纳「回车发送」/);
  await key('Escape');
  assert.deepEqual(await snapshot(),composed);
  await page.keyboard.insertText('继续');
  assert.equal((await snapshot())[0],composed[0]+'继续');
  await click('集中验收');
  await page.locator('#queue [data-item="1"]').click();
  await click('采纳第 2 版');
  assert.match(await detail(), /第 2 版 已采纳/);
  await page.locator('#queue [data-item="0"]').click();
  assert.match(await detail(), /C 版已采纳「回车发送」/);
  assert.deepEqual(errors, []);
  await page.close();
  console.log(width, height, 'OK');
}

(async () => {
  const browser = await chromium.launch({channel:'chrome',args:['--disable-background-networking']});
  try {
    console.log(browser.version());
    for (const size of [[1360,860],[900,640],[390,740],[320,568]]) await test(browser,...size);
  } finally { await browser.close(); }
})().catch(error => { console.error(error); process.exitCode = 1; });
