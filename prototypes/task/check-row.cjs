const assert = require('node:assert/strict')
const { join } = require('node:path')
const { pathToFileURL } = require('node:url')
const { chromium } = require('playwright')
const { withPage } = require('../../tools/quiet/web.cjs')

async function run(page) {
  const { width } = page.viewportSize()
  const errors = []
  page.on('pageerror', e => errors.push(e.message))
  page.on('request', request => {
    if (!request.url().startsWith('file:')) errors.push(request.url())
  })
  page.setDefaultTimeout(6000)
  if (width === 390) await page.emulateMedia({reducedMotion:'reduce'})
  const at = id => page.locator('#' + id)
  const row = at('task46')
  const key = k => page.keyboard.press(k)
  const location = () => page.evaluate(() => [
    document.querySelector('#brief').scrollTop, document.querySelector('#rows').scrollTop,
    ...Array.from(document.querySelectorAll('.entry'), el => el.getBoundingClientRect().y)
  ])
  const focus = async id => assert.equal(await page.evaluate(() => document.activeElement.id), id)
  const shot = async name => {
    if (process.argv.includes('--visual')) {
      await page.screenshot({path:join(process.env.WORK_ARTIFACTS, width + '-row-' + name + '.png')})
    }
  }
  const hint = visible => page.waitForFunction(show =>
    Number(getComputedStyle(document.getElementById('hint')).opacity) === Number(show), visible)
  await page.clock.install()
  await page.goto(pathToFileURL(join(__dirname,'row.html')).href)
  assert.equal((await at('rail').boundingBox()).width,288)
  assert.equal((await row.boundingBox()).width,266)
  assert.ok(Math.abs((await row.boundingBox()).height - 58.52) < 1)
  const projects = () => page.locator('.entry:not([hidden]) .project').allInnerTexts()
  assert.deepEqual(await projects(),['Work','Work','论文阅读','Atlas',''])
  assert.deepEqual(await page.locator('.entry .harness').evaluateAll(icons =>
    icons.map(icon => icon.getAttribute('aria-label'))),
    ['Codex','OpenCode','OpenCode','Codex','OpenCode','Codex'])
  assert.match(await row.getAttribute('aria-label'),/进行中.*Work.*OpenCode/)
  assert.equal(await at('hint').evaluate(el => getComputedStyle(el).opacity),'0')
  await at('brief').focus()
  await at('brief').evaluate(el => {
    el.scrollTop = 36
    const text = el.querySelector('p').firstChild
    getSelection().setBaseAndExtent(text, 8, text, 2)
  })
  if (width === 320) {
    await at('rows').evaluate(el => { el.scrollTop = 20 })
    assert.ok(await at('rows').evaluate(el => el.scrollTop > 0))
  }
  const before = await location()
  await shot('running')
  await page.clock.fastForward(5000)
  await focus('brief')
  assert.equal(await page.evaluate(() => getSelection().toString()),'用二十分钟复')
  assert.match(await row.getAttribute('aria-label'),/待验收.*Work.*OpenCode/)
  assert.deepEqual(await projects(),['Work','Work','论文阅读','Atlas',''])
  assert.deepEqual(await location(),before)
  await at('signal').evaluate(el => Promise.all(el.getAnimations().map(anim => anim.finished)))
  await shot('ready')
  if (process.argv.includes('--visual')) {
    await at('rail').screenshot({path:join(process.env.WORK_ARTIFACTS,width + '-task-list.png')})
  }
  const firstIcon = at('task42').locator('.harness').first()
  await firstIcon.hover()
  assert.match(await firstIcon.evaluate(el => getComputedStyle(el,'::after').content),/Codex/)
  await page.mouse.move(1,1)
  await row.hover()
  await hint(true)
  assert.match(await at('hint').innerText(),/320.*按钮/)
  assert.deepEqual(await location(),before)
  assert.ok(await at('hint').evaluate(el => el.scrollWidth <= el.clientWidth))
  assert.equal(await at('verb').evaluate(el => getComputedStyle(el).opacity),'1')
  await shot('hover')
  await page.mouse.move(1,1)
  await hint(false)
  // Opening by mouse must preserve even a partially scrolled first row.
  await row.click()
  await key('Escape')
  await focus('task46')
  assert.deepEqual(await location(),before)
  await at('brief').focus()
  await key('Tab')
  await focus('scope')
  await key('Tab')
  await focus('task42')
  await page.waitForFunction(() => getComputedStyle(document.querySelector('#task42 .hint')).opacity === '1')
  await key('Tab')
  await focus('task46')
  await hint(true)
  // Tabbing to a clipped neighbour can scroll it into view. Return to
  // the exact position at which Enter opened the result.
  const keyboardPosition = await location()
  await key('Enter')
  await at('result').waitFor()
  assert.match(await at('result').innerText(),/WK-46.*v2/)
  for (const size of [390,320]) {
    await at('size' + size).click()
    assert.equal(await at('sample').evaluate(el => el.offsetWidth), size)
    assert.ok(await at('expand').evaluate(el => {
      const rect = el.getBoundingClientRect()
      const area = document.querySelector('#sample').getBoundingClientRect()
      return rect.left > area.left && rect.right <= area.right && area.right <= innerWidth
    }))
  }
  await at('expand').click()
  assert.equal(await at('expand').getAttribute('aria-expanded'),'true')
  await shot('result')
  await key('Escape')
  await focus('task46')
  assert.deepEqual(await location(),keyboardPosition)
  assert.equal(await page.evaluate(() => getSelection().toString()),'用二十分钟复')
  await row.click()
  await at('back').click()
  await focus('task46')
  assert.deepEqual(await location(),keyboardPosition)
  assert.deepEqual(await page.evaluate(() => {
    const sel = getSelection()
    return [sel.toString(),sel.anchorOffset,sel.focusOffset]
  }),['用二十分钟复',8,2])
  await at('simulate').click()
  await row.click()
  assert.match(await at('result').innerText(),/进行中/)
  await page.clock.fastForward(5000)
  assert.match(await at('result').innerText(),/WK-46.*v2/)
  await focus('back')
  await key('Escape')
  await at('simulate').click()
  await row.hover()
  await row.focus()
  const anchored = await location()
  await page.clock.fastForward(5000)
  await focus('task46')
  assert.deepEqual(await location(),anchored)
  await at('simulate').click()
  await at('simulate').click()
  await focus('simulate')
  assert.equal(await at('count').innerText(),'2')
  await at('scope').selectOption('Work')
  assert.deepEqual(await projects(),['',''])
  assert.equal(await page.locator('.entry:visible .harness').count(),3)
  await shot('project')
  await at('scope').selectOption('Atlas')
  assert.equal(await row.isVisible(),false)
  assert.equal(await at('simulate').isVisible(),false)
  assert.equal(await at('count').innerText(),'0')
  await at('scope').selectOption('none')
  assert.deepEqual(await projects(),[''])
  assert.equal(await page.locator('.entry:visible .harness').count(),1)
  await at('scope').selectOption('all')
  assert.equal(await at('count').innerText(),'2')
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth),width)
  assert.deepEqual(errors,[])
  console.log(width,'WK-46 鼠标、键盘、交付与原位返回通过，外部请求 0')
}

async function main() {
  assert.equal(process.env.WORK_QUIET,'1')
  assert.ok(process.env.WORK_TEST_ROOT)
  for (const [width,height] of [[1200,820],[320,568],[390,680]]) {
    await withPage(chromium,run,{viewport:{width,height},channel:'chrome'})
  }
}
main().catch(error => {console.error(error); process.exitCode = 1})
