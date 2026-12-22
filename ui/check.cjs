const { strict: assert } = require("node:assert")
const { join } = require("node:path")
const { chromium } = require("playwright-core")
const { withPage } = require("../tools/quiet/web.cjs")
const { load } = require("./fixture.cjs")
async function check(page, width) {
  const errors = []
  page.setDefaultTimeout(6000)
  page.on("pageerror", (e) => errors.push(e.message))
  page.on("request", (r) => {
    if (!r.url().startsWith("file:")) errors.push(r.url())
  })
  const shot = async (name) => {
    assert(
      await page.evaluate(
        () => document.documentElement.scrollWidth <= innerWidth,
      ),
    )
    if (process.env.WORK_ARTIFACTS)
      await page.screenshot({
        animations: "disabled",
        path: join(process.env.WORK_ARTIFACTS, width + "-" + name + ".png"),
      })
  }
  await load(page)
  const snap = () =>
    page.evaluate(() => {
      const d = document.getElementById("draft")
      return [
        d.value,
        d.selectionStart,
        d.selectionEnd,
        d.selectionDirection,
        d.scrollTop,
        document.activeElement.id,
        document.getElementById("log").scrollTop,
      ]
    })
  assert.equal(await page.getAttribute("body", "data-ready"), "yes")
  assert.match(await page.textContent("#awake"), /1 项新交付/)
  await page.evaluate(() => {
    const n = document.getElementById("paper").firstChild
    getSelection().setBaseAndExtent(n, 28, n, 18)
    document.getElementById("log").scrollTop = 84
    return window.localBridge.checkpoint()
  })
  const before = await snap()
  await shot("paper")
  await page.click("#awake")
  await page.click("#arrivals .tinyRow")
  assert.match(await page.textContent("#dialogTitle"), /WK-42.*C 版/)
  assert.match(await page.textContent("#modal"), /对照稿 C/)
  await shot("report")
  await page.click('#modal [data-do="version"][data-id="B"]')
  assert.equal(await page.locator('#modal [data-do="reject"]').count(), 0)
  assert.match(await page.textContent("#dialogTitle"), /WK-42.*B 版/)
  await page.keyboard.press("Escape")
  assert.deepEqual(await snap(), before)
  assert.deepEqual(
    await page.evaluate(() => [
      getSelection().anchorOffset,
      getSelection().focusOffset,
    ]),
    [28, 18],
  )
  await page.fill(
    "#draft",
    "草稿第一行\n" + "这是第二行，写到一半。".repeat(30),
  )
  await page.evaluate(() => {
    const d = document.getElementById("draft")
    d.setSelectionRange(3, 10, "backward")
    d.scrollTop = 65
    d.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true }))
  })
  await page.keyboard.press("Meta+Period")
  assert.equal(await page.locator("#modal").isVisible(), false)
  await page.dispatchEvent("#draft", "compositionend", { bubbles: true })
  const original = await snap()
  await page.keyboard.press("Meta+Period")
  await page.click('#modal .report[data-id="1"]')
  await page.waitForFunction(() =>
    document.getElementById("dialogTitle").textContent.includes("WK-43"),
  )
  await page.click('#modal [data-do="later"]')
  await page.waitForSelector("#modal", { state: "hidden" })
  assert.deepEqual(await snap(), original)
  await page.keyboard.insertText("继续")
  assert.match(await page.inputValue("#draft"), /^草稿第继续/)
  await page.keyboard.press("Meta+Period")
  assert.match(await page.textContent("#modal"), /已暂缓/)
  assert.equal(
    await page.locator('#modal [data-do="version"][data-id="B"]').count(),
    0,
  )
  await page.click('#modal [data-do="later"]')
  await page.waitForSelector("#modal", { state: "hidden" })
  await page.keyboard.press("Meta+Period")
  assert.doesNotMatch(await page.textContent("#modal"), /已暂缓/)
  await page.click('#modal .report[data-id="0"]')
  await page.waitForFunction(() =>
    document.getElementById("dialogTitle").textContent.includes("WK-42"),
  )
  assert.doesNotMatch(await page.textContent("#modal"), /已暂缓/)
  await page.click('#modal [data-do="reject"]')
  await page.fill("#comment", "<img src=x> 只记录这份")
  await page.click('#modal button[type="submit"]')
  await page.waitForSelector("#modal", { state: "hidden" })
  assert.deepEqual(
    await page.evaluate(() =>
      window.writes
        .filter((c) => c.decision)
        .map((c) => [c.decision.action, c.decision.target]),
    ),
    [
      ["defer", "WK-43"],
      ["resume", "WK-43"],
      ["return", "WK-42"],
    ],
  )
  await page.keyboard.press("Meta+Period")
  assert.match(await page.textContent("#modal"), /只记录这份/)
  assert.equal(await page.locator("#modal img").count(), 0)
  await page.keyboard.press("Escape")
  await page.evaluate(() => {
    window.rejectWrite = true
  })
  await page.fill("#draft", "冲突时留在窗口")
  await page.waitForSelector("#recovery")
  assert.equal(await page.inputValue("#draft"), "冲突时留在窗口")
  await page.fill("#draft", "冲突后继续写的半句")
  await page.evaluate(() => navigateSession(1))
  await page.fill("#draft", "这个模拟会话不能写入论文")
  await page.click("#back")
  assert.equal(await page.inputValue("#draft"), "冲突后继续写的半句")
  await page.evaluate(() => {
    window.rejectWrite = false
  })
  await page.click("#retry")
  await page.waitForSelector("#recovery", { state: "hidden" })
  assert.equal(
    await page.evaluate(() => window.writes.at(-1).scene.draft),
    "冲突后继续写的半句",
  )
  assert.equal(
    await page.evaluate(() =>
      window.writes.some((c) => c.scene.draft.includes("这个模拟会话")),
    ),
    false,
  )
  assert.deepEqual(errors, [])
  console.log(
    width,
    "PASS D13 report, selection, IME events, focus, decisions, conflict, zero network",
  )
}
;(async () => {
  for (const [width, height] of [
    [820, 720],
    [340, 500],
  ]) {
    await withPage(chromium, (p) => check(p, width), {
      viewport: { width, height },
      channel: "chrome",
    })
  }
  await withPage(
    chromium,
    async (p) => {
      await load(p, { protocol: 2 })
      assert.equal(await p.getAttribute("body", "data-ready"), "error")
      assert.deepEqual(await p.evaluate(() => window.calls), ["read"])
      console.log("PASS unsupported protocol refused before write")
    },
    { channel: "chrome" },
  )
})().catch((e) => {
  console.error(e)
  process.exitCode = 1
})
