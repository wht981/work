const { strict: assert } = require("node:assert")
const { join, resolve } = require("node:path")
const { pathToFileURL } = require("node:url")
const { chromium } = require("playwright-core")
const { withPage } = require("../tools/quiet/web.cjs")
const fixture = require("../contracts/sample.json")

async function check(page, width) {
  const outbound = []
  page.on("request", (r) => {
    if (!r.url().startsWith("file:")) outbound.push(r.url())
  })
  await page.route(/^https?:/, (r) => r.abort())
  await page.addInitScript((fixture) => {
    const state = {
      scene: fixture.scene,
      report: fixture.reports[0],
      paper: fixture.paper,
      revision: 0,
      decision: null,
    }
    window.writes = []
    window.__TAURI__ = {
      core: {
        invoke: async (cmd, { change } = {}) => {
          if (cmd === "read") return structuredClone(state)
          if (
            cmd !== "save" ||
            change.expected !== state.revision ||
            window.rejectWrite
          )
            throw Error("conflict")
          window.writes.push(change)
          state.scene = change.scene
          if (change.decision) state.decision = change.decision
          return ++state.revision
        },
      },
    }
  }, fixture)
  await page.goto(pathToFileURL(resolve("app/dist/index.html")).href)
  await page.waitForSelector("body[data-ready]")
  const snap = () =>
    page.evaluate(() =>
      ["paper", "draft"].map((id) => {
        const e = document.getElementById(id)
        return [
          e.value,
          e.selectionStart,
          e.selectionEnd,
          e.selectionDirection,
          e.scrollTop,
          document.activeElement === e,
        ]
      }),
    )
  const shot = async (name) => {
    assert(
      await page.evaluate(
        () => document.documentElement.scrollWidth <= innerWidth,
      ),
    )
    if (process.env.WORK_ARTIFACTS)
      await page.screenshot({
        path: join(process.env.WORK_ARTIFACTS, width + "-" + name + ".png"),
      })
  }
  await page.evaluate(() => {
    const p = document.getElementById("paper")
    p.setSelectionRange(18, 28, "backward")
    p.scrollTop = 90
  })
  const original = await snap()
  await shot("paper")
  await page.click("#director")
  await page.waitForSelector("dialog[open]")
  assert.match(await page.textContent("#source"), /WK-42.*C 版/)
  await shot("report")
  await page.keyboard.press("Escape")
  assert.deepEqual(await snap(), original)
  await page.fill(
    "#draft",
    "草稿第一行\n" + "这是第二行，写到一半。".repeat(30),
  )
  await page.evaluate(() => {
    const d = document.getElementById("draft")
    d.setSelectionRange(3, 10, "backward")
    d.scrollTop = 65
    d.dispatchEvent(new CompositionEvent("compositionstart"))
    document.getElementById("director").click()
  })
  assert.equal(await page.locator("dialog").isVisible(), false)
  await page.dispatchEvent("#draft", "compositionend")
  const before = await snap()
  await page.keyboard.press("Meta+Period")
  await page.fill("#reason", "读完这段再看")
  await page.click("#defer")
  await page.waitForSelector("dialog", { state: "hidden" })
  assert.deepEqual(await snap(), before)
  await page.keyboard.insertText("继续")
  assert.match(await page.inputValue("#draft"), /^草稿第继续/)
  await page.click("#director")
  assert.match(await page.textContent("#last"), /已暂缓.*读完这段再看/)
  await page.click("#return")
  await page.waitForSelector("dialog", { state: "hidden" })
  assert.deepEqual(
    await page.evaluate(() =>
      window.writes.filter((w) => w.decision).map((w) => w.decision.action),
    ),
    ["defer", "return"],
  )
  await page.evaluate(() => {
    window.rejectWrite = true
  })
  await page.fill("#draft", "冲突时留在窗口")
  await page.waitForSelector("#status[data-error]")
  assert.equal(await page.inputValue("#draft"), "冲突时留在窗口")
  await page.evaluate(() => {
    window.rejectWrite = false
  })
  await page.click("#retry")
  await page.waitForSelector("#recovery", {state: "hidden"})
  assert.equal(await page.evaluate(() => window.writes.at(-1).scene.draft), "冲突时留在窗口")
  assert.deepEqual(outbound, [])
  console.log(
    width,
    "PASS selection, IME events, focus, actions, conflict, zero network",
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
})().catch((e) => {
  console.error(e)
  process.exitCode = 1
})
