const assert = require('node:assert/strict')
const path = require('node:path')
const {pathToFileURL} = require('node:url')
const {chromium} = require('playwright')
const {withPage} = require('../../tools/quiet/web.cjs')
const local = file => pathToFileURL(path.join(__dirname, file)).href

async function isolated(page) {
  // No sample page, global selectors, or host styles to rely on.
  const source = require('node:fs').readFileSync(path.join(__dirname, 'project-row.js'), 'utf8')
  await page.addScriptTag({content:source})
  await page.evaluate(() => { window.previous = window.WorkProjectRow })
  await page.addScriptTag({content:source})
  const result = await page.evaluate(() => {
    const api = window.WorkProjectRow
    const host = document.createElement('div')
    document.body.append(host)
    const root = host.attachShadow({mode:'open'})
    const sheet = new CSSStyleSheet()
    sheet.replaceSync(api.css)
    root.adoptedStyleSheets = [sheet]
    const log = []
    const row = api.create({
      id:'test', title:'<img src=x>', hint:'<b>提示</b>', expanded:false, current:true,
      onToggle:(expanded,id,button) => log.push([expanded,id,button.dataset.action]),
      onMaterials:(id,button) => log.push([id,button.dataset.action])
    })
    root.append(row)
    const [toggle,materials] = row.querySelectorAll('button')
    toggle.click()
    materials.click()
    return {
      same:api === window.previous, api:api.api, revision:api.revision, count:row.children.length,
      safe:!row.querySelector('img,b,button button') && row.textContent.includes('<img src=x>'),
      current:toggle.getAttribute('aria-current'), expanded:toggle.getAttribute('aria-expanded'),
      font:getComputedStyle(toggle).fontSize, log
    }
  })
  assert.deepEqual(result, {
    same:true, api:1, revision:'P2', count:2, safe:true, current:'true',
    expanded:'false', font:'13px', log:[[true,'test','toggle'],['test','materials']]
  })
}

async function sample(page, width) {
  const errors = []
  const allowed = ['row.html','project-row.js','row.css','row.js'].map(local)
  const requests = []
  page.on('request', r => requests.push(r.url()))
  page.on('pageerror', e => errors.push(e.message))
  page.setDefaultTimeout(3500)
  const reduced = width === 390
  await page.emulateMedia({reducedMotion:reduced ? 'reduce' : 'no-preference'})
  await page.goto(local('row.html'))
  const at = s => page.locator(s)
  const row = key => at('[data-key="' + key + '"]')
  const toggle = key => row(key).locator('[data-action=toggle]')
  const materials = key => row(key).locator('[data-action=materials]')
  const isFocused = node => node.evaluate(el => el === document.activeElement)
  const press = key => page.keyboard.press(key)
  const list = key => at('#sessions-' + key)
  const checkOpen = async (key, open) => {
    assert.equal(await toggle(key).getAttribute('aria-expanded'), String(open))
    assert.equal(await list(key).isVisible(), open)
    assert.equal(await toggle(key).getAttribute('aria-controls'), 'sessions-' + key)
  }
  const shot = async suffix => {
    assert.equal(await at('aside,#rows,.work-project,dialog').evaluateAll(nodes =>
      nodes.every(n => n.scrollWidth <= n.clientWidth + 1)), true)
    if (!process.argv.includes('--visual')) return
    await page.evaluate(() => Promise.all(document.getAnimations().map(a => a.finished.catch(() => {}))))
    await page.screenshot({
      path:path.join(process.env.WORK_ARTIFACTS, 'row-' + width + '-' + suffix + '.png')
    })
  }
  assert.equal((await at('aside').boundingBox()).width, 288)
  assert.equal(await at('.work-project button button,.work-project ul').count(), 0)
  assert.equal(await at('[aria-current=true]').count(), 1)
  assert.equal(await at('.work-project').count(), 5)
  assert.equal(await at('h1').innerText(),'Project 列表')
  assert.equal(await at('.work-project [aria-current]').count(), 0)
  assert.equal(await row('work').evaluate(el => getComputedStyle(el).backgroundColor), 'rgba(0, 0, 0, 0)')
  assert.equal((await row('work').boundingBox()).height, 32)
  const sessions = list('work').locator('button')
  const activeMeta = at('.session .meta:visible')
  assert.equal((await sessions.first().boundingBox()).height, 28)
  assert.equal(await activeMeta.count(), 0)
  assert.ok(await at('.session').evaluateAll(nodes => nodes.length === 11 && nodes.every(node =>
    /(?:Codex|OpenCode) · (?:[A-Z]+-|#)\d+/.test(node.querySelector('.meta').textContent))))
  await shot('start')
  const below = await row('work-ui').boundingBox()
  await sessions.nth(1).hover()
  assert.equal(await activeMeta.innerText(),'Codex · WK-42')
  await shot('session')
  await sessions.nth(2).hover()
  assert.equal(await activeMeta.innerText(),'OpenCode · #128')
  assert.deepEqual(await row('work-ui').boundingBox(),below)
  await sessions.nth(2).click()
  assert.equal(await sessions.nth(2).getAttribute('aria-current'),'true')
  assert.equal(await at('[aria-current=true]').count(), 1)
  await at('h1').hover()
  assert.equal(await activeMeta.count(), 0)
  await press('Shift+Tab')
  assert.equal(await activeMeta.innerText(),'Codex · WK-42')
  await sessions.first().hover()
  assert.equal(await activeMeta.innerText(),'Codex · WK-40')
  assert.ok(await isFocused(sessions.nth(1)))
  await at('h1').hover()
  assert.equal(await activeMeta.count(),0)
  await checkOpen('work',true)
  await checkOpen('atlas-ui',false)
  const first = toggle('work')
  await first.click()
  await checkOpen('work',false)
  assert.ok(await isFocused(first))
  await press('Enter')
  await checkOpen('work',true)
  await press('Space')
  await checkOpen('work',false)
  await first.evaluate(b => b.dispatchEvent(new KeyboardEvent('keydown', {key:'ArrowRight',isComposing:true})))
  await checkOpen('work',false)
  await press('ArrowRight')
  await press('ArrowRight')
  await checkOpen('work',true)
  await press('ArrowLeft')
  await checkOpen('work',false)
  for (const scope of ['Work','Atlas']) {
    assert.equal(await page.getByRole('button', {name:'材料，前端，'+scope,exact:true}).count(), 1)
    assert.equal(await page.getByRole('button', {name:new RegExp('^前端，'+scope)}).count(), 1)
  }
  const other = await row('atlas-ui').boundingBox()
  await toggle('work-ui').hover()
  assert.ok(await isFocused(first))
  assert.deepEqual(await row('atlas-ui').boundingBox(),other)
  await page.waitForFunction(() =>
    getComputedStyle(document.querySelector('[data-key="work-ui"] [data-action=materials]')).opacity === '1')
  if (reduced) assert.equal(await materials('work-ui').evaluate(el => getComputedStyle(el).transitionDuration),'0s')
  await shot('hover')
  await materials('work-ui').click()
  assert.equal(await at('dialog h2').innerText(),'Work / 前端')
  await checkOpen('work-ui',false)
  await press('Escape')
  assert.ok(await isFocused(materials('work-ui')))
  await press('Tab')
  assert.ok(await isFocused(toggle('atlas-ui')))
  await press('Enter')
  await checkOpen('atlas-ui',true)
  await checkOpen('work-ui',false)
  assert.match(await list('atlas-ui').innerText(),/搜索建议/)
  await press('Tab')
  assert.ok(await isFocused(materials('atlas-ui')))
  await press('Enter')
  assert.match(await at('dialog').innerText(), /Atlas \/ 前端[\s\S]*搜索页 A 版/)
  await shot('materials')
  await at('dialog button').click()
  assert.ok(await isFocused(materials('atlas-ui')))
  await checkOpen('atlas-ui',true)
  await at('select').selectOption('peek')
  assert.ok(await row('work').locator('.hint').isVisible())
  await at('select').selectOption('always')
  await page.waitForFunction(() =>
    getComputedStyle(document.querySelector('[data-key="reading"] [data-action="materials"]')).opacity === '1')
  await at('select').selectOption('compact')
  await page.setViewportSize({width,height:380})
  for (const key of ['work','work-ui','reading']) {
    if (await list(key).isHidden()) await toggle(key).click()
  }
  await toggle('long').click()
  await checkOpen('long',true)
  assert.ok(await row('long').locator('strong').evaluate(el => el.scrollWidth <= el.clientWidth && el.clientHeight > 20))
  const child = await list('long').locator('li').first().boundingBox()
  assert.ok(child.y + child.height <= (await at('#rows').boundingBox()).y + (await at('#rows').boundingBox()).height + 1, '展开后看到第一条会话')
  await shot('long')
  const scroll = await at('#rows').evaluate(el => el.scrollTop)
  assert.ok(scroll > 0)
  await press('Tab')
  await press('Enter')
  await press('Escape')
  assert.ok(await isFocused(materials('long')))
  assert.equal(await at('#rows').evaluate(el => el.scrollTop), scroll)
  await checkOpen('long',true)
  // Exercise every harness/link pair at the actual sidebar width.
  for (const session of await at('.session').all()) {
    await session.hover()
    assert.equal(await activeMeta.count(), 1)
    assert.ok(await session.locator('.meta').isVisible())
    if (await session.getAttribute('data-float')) {
      const meta = await activeMeta.boundingBox()
      const region = await at('#rows').boundingBox()
      assert.ok(meta.y >= region.y && meta.y+meta.height <= region.y+region.height)
      await shot('overflow')
    }
    const title = session.locator('.title')
    const [needed, available] = await title.evaluate(el => [el.scrollWidth,el.clientWidth])
    assert.ok(needed <= available, [await title.innerText(), needed, available].join(' '))
    assert.ok(await session.evaluate(el => el.scrollWidth <= el.clientWidth))
  }
  await at('h1').hover()
  assert.equal(await activeMeta.count(), 0)
  assert.deepEqual(errors,[])
  assert.deepEqual(requests.sort(),allowed.sort())
  console.log(width, 'ProjectRow OK')
}

;(async () => {
  await withPage(chromium, isolated, {channel:'chrome'})
  console.log('ProjectRow isolated ShadowRoot OK')
  for (const [width,height] of [[1200,820],[390,680],[320,568]]) {
    await withPage(chromium, page => sample(page,width), {channel:'chrome',viewport:{width,height}})
  }
})().catch(error => {console.error(error); process.exitCode=1})
