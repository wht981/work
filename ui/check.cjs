const { strict: assert } = require("node:assert")
const { join } = require("node:path")
const { chromium } = require("playwright-core")
const { withPage } = require("../tools/quiet/web.cjs")
const { load } = require("./fixture.cjs")
// CI validates only the committed catalog. Other worktrees are optional local evidence.
const { execFileSync } = require("node:child_process")
execFileSync("python3", ["-I", "-B", "ui/acceptance/check.py"], { stdio: "inherit" })
execFileSync("python3", ["-I", "-B", "-m", "unittest", "discover", "-s", "ui/acceptance"], { stdio: "inherit" })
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
  await load(page, { history: true })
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
  assert.match(
    await page.textContent("#modal"),
    /test-b.*B 版回归通过，未覆盖 C/,
  )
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
async function previewReport(page) {
  page.setDefaultTimeout(5000)
  await load(page, { history: true })
  // Entering the tray can checkpoint the paper selection on blur. Make that
  // write explicit and separate it from the zero-IPC preview interval.
  await page.fill("#draft", "保留预览前的草稿")
  await page.keyboard.press("Alt+j")
  await page.click("#taskTab")
  if (await page.isVisible("#clearArrivals")) await page.click("#clearArrivals")
  const row = page.locator('#trayRows [data-event="design-c"] .openEntry')
  const card = page.locator("#reportPeek")
  const trace = () => page.evaluate(async () => {
    await window.localBridge.checkpoint()
    return { calls: window.calls, writes: window.writes }
  })
  const before = await trace()
  assert.equal(before.writes.at(-1).scene.draft, "保留预览前的草稿")
  assert(before.writes.every(change => !change.decision))
  assert.equal(before.calls[0], "read")
  assert(before.calls.slice(1).every(cmd => cmd === "save"))
  await row.hover()
  await card.waitFor()
  const text = await card.innerText()
  assert.match(text, /WK-42.*C 版/)
  assert.match(text, /尚未验证系统输入法/)
  assert.doesNotMatch(text, /B 版回归通过|WK-43/)
  const box = await card.boundingBox()
  const { width, height } = page.viewportSize()
  assert(box.x >= 0 && box.x + box.width <= width)
  assert(box.y >= 0 && box.y + box.height <= height)
  if (process.env.WORK_ARTIFACTS)
    await page.screenshot({ animations: "disabled", path: join(process.env.WORK_ARTIFACTS, width + "-preview.png") })
  await page.mouse.move(0, 0)
  await card.waitFor({ state: "detached" })
  await row.focus()
  await card.waitFor()
  assert.equal(await row.getAttribute("aria-describedby"), "reportPeek")
  await page.keyboard.press("Escape")
  await card.waitFor({ state: "detached" })
  assert.equal(await row.getAttribute("aria-describedby"), null)
  assert(await row.evaluate(el => el === document.activeElement))
  assert.deepEqual(await trace(), before)
  await page.keyboard.press("Enter")
  await page.waitForSelector("#modal[open]")
  assert.match(await page.innerText("#dialogTitle"), /WK-42/)
  console.log("PASS read-only report preview", width)
}
async function queueTarget(page) {
  page.setDefaultTimeout(5500)
  await load(page)
  await page.keyboard.press("Meta+Period")
  await page.click('#modal .report[data-id="1"]')
  await page.waitForFunction(() =>
    document.getElementById("dialogTitle").textContent.includes("WK-43"),
  )
  await page.keyboard.press("Escape")
  await page.keyboard.press("Alt+j")
  await page.click("#taskTab")
  if (await page.isVisible("#clearArrivals")) await page.click("#clearArrivals")
  const row = page
    .locator("#trayRows .entry")
    .filter({ hasText: "确定输入框的回车行为" })
  assert.match(await row.textContent(), /WK-43/)
  assert.equal(await row.getAttribute("data-event"), "ime-c")
  await row.locator('[data-action="hold"]').click()
  await page.waitForFunction(() => window.writes.some((c) => c.decision))
  assert.deepEqual(
    await page.evaluate(() => window.writes.find((c) => c.decision).decision),
    {
      target: "WK-43",
      event: "ime-c",
      version: "C",
      action: "defer",
      reason: "",
    },
  )
  assert.equal(await page.textContent("#stream .jobrow .meta"), "WK-43")
  assert.match(await page.textContent("#stream .jobrow .status"), /已暂缓/)
  assert.match(await row.textContent(), /WK-43/)
  await page.keyboard.press("Meta+Period")
  await page.click('#modal .report[data-id="0"]')
  await page.waitForFunction(() =>
    document.getElementById("dialogTitle").textContent.includes("WK-42"),
  )
  assert.equal(await page.textContent('#modal [data-do="later"]'), "暂缓")
  await page.keyboard.press("Escape")
  assert.equal(await page.textContent("#stream .jobrow .meta"), "WK-42")
  assert.doesNotMatch(
    await page.textContent("#stream .jobrow .status"),
    /已暂缓/,
  )
  console.log("PASS queue target, linked task, independent decisions")
}
async function lostReadback(page) {
  page.setDefaultTimeout(6000)
  await load(page)
  await page.keyboard.press("Meta+Period")
  await page.evaluate(() => {
    window.rejectRead = true
  })
  await page.click('#modal [data-do="later"]')
  await page.waitForSelector("#modal", { state: "hidden" })
  await page.keyboard.press("Meta+Period")
  assert.match(await page.textContent("#modal"), /无法核实/)
  assert.equal(
    await page
      .locator('#modal [data-do="later"],#modal [data-do="reject"]')
      .count(),
    0,
  )
  assert.equal(
    await page.evaluate(() => window.writes.filter((c) => c.decision).length),
    1,
  )
  console.log("PASS committed decision is not retried on lost readback")
}
async function returned(page) {
  page.setDefaultTimeout(6000)
  await load(page)
  const open = () => page.keyboard.press("Meta+Period")
  const reject = async (reason) => {
    await page.click('#modal [data-do="reject"]')
    await page.fill("#comment", reason)
    await page.click('#modal button[type="submit"]')
    await page.waitForSelector("#modal", { state: "hidden" })
  }
  await open()
  assert.equal(
    await page.locator('#modal [data-do="version"][data-id="B"]').count(),
    0,
  )
  assert.doesNotMatch(
    await page.textContent("#modal"),
    /B 版测试通过|B 版回归通过/,
  )
  await reject("第一份")
  await open()
  assert.equal(await page.locator('#modal [data-do="reject"]').count(), 0)
  await page.click('#modal .report[data-id="1"]')
  await page.waitForFunction(() =>
    document.getElementById("dialogTitle").textContent.includes("WK-43"),
  )
  await reject("第二份")
  assert.equal(await page.textContent("#stream .jobrow .status"), "已全部退回")
  await open()
  assert.equal(
    await page.locator("#modal .report").filter({ hasText: "已退回" }).count(),
    2,
  )
  assert.equal(
    await page
      .locator('#modal [data-do="later"], #modal [data-do="reject"]')
      .count(),
    0,
  )
  await page.keyboard.press("Escape")
  await page.keyboard.press("Alt+j")
  await page.click("#taskTab")
  if (await page.isVisible("#clearArrivals")) await page.click("#clearArrivals")
  const row = page.locator('#trayRows [data-event="ime-c"]')
  assert.equal(await row.count(), 1)
  assert.equal(await row.locator("[data-action]").count(), 0)
  assert.match(await row.textContent(), /两份报告均已退回/)
  console.log("PASS no invented B, both returned, no pending action")
}
async function legacyHeld(page) {
  page.setDefaultTimeout(6000)
  await load(page, { legacy: true, held: true })
  await page.keyboard.press("Alt+j")
  await page.click("#taskTab")
  const row = page.locator('#trayRows .entry[data-event="design-c"]')
  assert.equal(await row.count(), 1)
  assert.equal(await row.locator("[data-action]").count(), 0)
  await row.locator(".openEntry").click()
  await page.waitForSelector("#modal[open]")
  assert.equal(
    await page
      .locator('#modal [data-do="later"],#modal [data-do="reject"]')
      .count(),
    0,
  )
  await page.keyboard.press("Escape")
  await page.fill("#draft", "旧核心仍可记笔记")
  await page.evaluate(() => window.localBridge.checkpoint())
  const writes = await page.evaluate(() => window.writes)
  assert.equal(writes.at(-1).scene.draft, "旧核心仍可记笔记")
  assert.equal(
    writes.some((c) => c.decision),
    false,
  )
  console.log(
    "PASS legacy held report appears once, read-only with editable draft",
  )
}
async function historical(page) {
  page.setDefaultTimeout(6000)
  await load(page, { currentVersion: "D" })
  assert.match(await page.textContent("#stream .jobrow .status"), /已过时/)
  assert.doesNotMatch(await page.textContent("#awake"), /1 项新交付/)
  await page.keyboard.press("Meta+Period")
  assert.match(await page.textContent("#modal"), /当前为 D 版/)
  assert.equal(
    await page
      .locator('#modal [data-do="later"],#modal [data-do="reject"]')
      .count(),
    0,
  )
  await page.click('#modal .report[data-id="1"]')
  await page.waitForFunction(() =>
    document.getElementById("dialogTitle").textContent.includes("WK-43"),
  )
  await page.click('#modal .report[data-id="0"]')
  await page.waitForSelector('#modal [role="alert"]')
  assert.match(await page.textContent("#dialogTitle"), /WK-43/)
  await page.keyboard.press("Escape")
  await page.fill("#draft", "换版仍然可以继续写")
  await page.evaluate(() => window.localBridge.checkpoint())
  assert.equal(
    await page.evaluate(() => window.writes.at(-1).scene.draft),
    "换版仍然可以继续写",
  )
  assert.equal(
    await page.evaluate(() => window.writes.some((c) => c.decision)),
    false,
  )
  console.log("PASS historical report, no stale decision and editable draft")
}
;(async () => {
  for (const width of [1240, 340])
    await withPage(chromium, previewReport, {
      viewport: { width, height: width === 340 ? 550 : 820 }, channel: "chrome",
    })
  await require("./check-handoff.cjs")()
  await withPage(chromium, lostReadback, {
    viewport: { width: 820, height: 720 },
    channel: "chrome",
  })
  await withPage(chromium, returned, {
    viewport: { width: 820, height: 720 },
    channel: "chrome",
  })
  await withPage(chromium, legacyHeld, {
    viewport: { width: 820, height: 720 },
    channel: "chrome",
  })
  await withPage(chromium, historical, {
    viewport: { width: 820, height: 720 },
    channel: "chrome",
  })
  await withPage(chromium, queueTarget, {
    viewport: { width: 1360, height: 860 },
    channel: "chrome",
  })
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
