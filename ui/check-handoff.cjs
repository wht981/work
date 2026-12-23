const assert = require("node:assert/strict")
const { load } = require("./fixture.cjs")
const { withPage } = require("../tools/quiet/web.cjs")
const { chromium } = require("playwright-core")

async function historicalDecision(page, action) {
  await load(page, { history: true })
  await page.keyboard.press("Meta+Period")
  await page.click(`#modal [data-do="${action}"]`)
  if (action === "reject") {
    await page.fill("#comment", "仅退回这个建议")
    await page.click('#modal button[type="submit"]')
  }
  await page.waitForSelector("#modal", { state: "hidden" })
  await page.keyboard.press("Meta+Period")
  const current = await page.innerText("#modal")
  assert.match(current, action === "reject" ? /仅退回这个建议/ : /已暂缓/)
  const writes = await page.evaluate(() => window.writes.length)
  await page.click('#modal [data-do="version"][data-id="B"]')
  const past = await page.innerText("#modal")
  assert.match(past, /WK-42.*B 版/)
  assert.match(past, /历史版本/)
  assert.match(past, /test-b/)
  assert.match(past, /B 版回归通过，未覆盖 C/)
  assert.doesNotMatch(
    past,
    /已退回|已暂缓|仅退回这个建议|手选一份|这份建议|关联会话|处理记录/,
  )
  assert.equal(
    await page
      .locator(
        '#modal .byline, #modal .report, #modal [data-do="later"], #modal [data-do="reject"]',
      )
      .count(),
    0,
  )
  await page.click('#modal .foot [data-do="version"]')
  assert.equal(await page.innerText("#modal"), current)
  assert.equal(await page.evaluate(() => window.writes.length), writes)
  console.log("PASS read-only B and unchanged C after", action)
}

async function lostReceipt(page, fault) {
  await load(page)
  await page.fill("#draft", "保留原文和我的半句")
  await page.evaluate(() => window.localBridge.checkpoint())
  await page.keyboard.press("Meta+Period")
  await page.click('#modal [data-do="reject"]')
  await page.fill("#comment", "只对 WK-42 的意见")
  await page.evaluate((mode) => {
    const ipc = window.__TAURI__.core,
      invoke = ipc.invoke
    window.trace = []
    ipc.invoke = async (cmd, args) => {
      window.trace.push(cmd)
      if (cmd === "save") {
        if (mode !== "before") await invoke(cmd, args)
        throw Error("transport interrupted")
      }
      const response = await invoke(cmd, args)
      if (cmd === "read") {
        if (mode === "offline") throw Error("read unavailable")
        if (mode === "selection") response.report.event = "ime-c"
        if (mode === "target") response.report.target = "WK-43"
        if (mode === "version") response.current_version = "D"
        if (mode === "revision") response.revision++
        if (mode === "scene") response.scene.note.start++
        if (mode === "draft") response.scene.draft = "别的草稿"
        if (mode === "decision") response.decision.reason = "别人的意见"
        if (mode === "projection") response.review.first.decision = null
      }
      return response
    }
  }, fault)
  await page.click('#modal button[type="submit"]')
  await page.waitForFunction(
    () =>
      !document.querySelector("#modal[open]") ||
      document.querySelector("#modal [role=alert]"),
  )
  assert.deepEqual(await page.evaluate(() => window.trace), ["save", "read"])
  assert.equal(await page.inputValue("#draft"), "保留原文和我的半句")
  if (fault === "committed") {
    assert.equal(await page.isVisible("#modal"), false)
    assert.match(await page.innerText("#stream .jobrow .status"), /已退回/)
    await page.keyboard.press("Meta+Period")
    assert.match(await page.innerText("#modal"), /只对 WK-42 的意见/)
  } else {
    assert.match(await page.innerText("#modal [role=alert]"), /未知/)
    assert.equal(await page.inputValue("#comment"), "只对 WK-42 的意见")
    await page.evaluate(() => window.finishWork(true))
    assert.equal(await page.inputValue("#comment"), "只对 WK-42 的意见")
    await page.keyboard.press("Escape")
    if (await page.isVisible("#modal")) await page.keyboard.press("Escape")
    assert.equal(await page.inputValue("#pendingComment"), "只对 WK-42 的意见")
    await page.fill("#draft", "还能保留新输入")
    await page.evaluate(() => window.localBridge.checkpoint())
    assert.match(await page.innerText("#saveState"), /未知/)
    assert.equal(await page.isVisible("#retry"), false)
    await page.keyboard.press("Meta+Period")
    assert.match(await page.innerText("#modal"), /未知/)
    assert.equal(
      await page
        .locator("#modal [data-do=reject], #modal [data-do=later]")
        .count(),
      0,
    )
    assert.deepEqual(await page.evaluate(() => window.trace), ["save", "read"])
  }
  assert.equal(
    await page.evaluate(() => window.writes.filter((c) => c.decision).length),
    fault === "before" ? 0 : 1,
  )
  console.log("PASS save receipt", fault)
}

async function draftReceipt(page) {
  await load(page, { held: true })
  await page.focus("#draft")
  await page.evaluate(async () => {
    await window.localBridge.checkpoint()
    const ipc = window.__TAURI__.core,
      invoke = ipc.invoke
    window.trace = []
    ipc.invoke = async (cmd, args) => {
      window.trace.push(cmd)
      const result = await invoke(cmd, args)
      if (cmd === "save") throw Error("lost reply")
      return result
    }
    const field = document.querySelector("#draft")
    for (const text of ["第一句", "第一句继续写"]) {
      field.value = text
      field.dispatchEvent(new Event("input", { bubbles: true }))
    }
    await window.localBridge.checkpoint()
  })
  assert.deepEqual(await page.evaluate(() => window.trace), [
    "save",
    "read",
    "save",
    "read",
  ])
  assert.deepEqual(
    await page.evaluate(() =>
      window.writes.slice(-2).map((w) => w.scene.draft),
    ),
    ["第一句", "第一句继续写"],
  )
  assert.match(await page.innerText("#saveState"), /已存本机/)
  await page.keyboard.press("Meta+Period")
  await page.click('#modal [data-do="later"]')
  await page.waitForSelector("#modal", { state: "hidden" })
  assert.doesNotMatch(await page.innerText("#stream .jobrow .status"), /已暂缓/)
  assert.deepEqual(
    await page.evaluate(() =>
      window.writes.filter((w) => w.decision).map((w) => w.decision.action),
    ),
    ["resume"],
  )
  console.log("PASS queued draft snapshots and resume on lost replies")
}

async function selectionReceipt(page, fault) {
  await load(page, { held: true })
  await page.fill("#draft", "换选前未丢的草稿")
  await page.evaluate(() => window.localBridge.checkpoint())
  await page.keyboard.press("Meta+Period")
  await page.evaluate((mode) => {
    const ipc = window.__TAURI__.core,
      invoke = ipc.invoke
    const alterOrigin = (snapshot) => {
      if (mode.endsWith("-source")) snapshot.report.source = "other"
      if (mode.endsWith("-account")) snapshot.report.account = "another"
      return snapshot
    }
    window.trace = []
    ipc.invoke = async (cmd, args) => {
      window.trace.push(cmd)
      if (cmd === "select_report") {
        if (mode === "refused") throw "stale selection"
        if (mode.startsWith("direct"))
          return alterOrigin(await invoke(cmd, args))
        if (mode !== "before") await invoke(cmd, args)
        throw Error("lost selection reply")
      }
      const actual = await invoke(cmd, args)
      if (cmd === "read") {
        if (mode.startsWith("read-")) return alterOrigin(actual)
        if (mode === "offline") throw Error("read unavailable")
        if (mode === "target") actual.report.target = "WK-42"
        if (mode === "scene") actual.scene.draft = "不同的现场"
        if (mode === "decision") actual.decision = actual.review.first.decision
        if (mode === "revision") actual.revision++
      }
      return actual
    }
  }, fault)
  await page.click('#modal .report[data-id="1"]')
  await page.waitForFunction(
    () =>
      document.querySelector("#dialogTitle").textContent.includes("WK-43") ||
      document.querySelector("#modal [role=alert]"),
  )
  const trace = fault.startsWith("direct")
    ? ["select_report"]
    : ["select_report", "read"]
  assert.deepEqual(await page.evaluate(() => window.trace), trace)
  assert.equal(await page.inputValue("#draft"), "换选前未丢的草稿")
  assert.doesNotMatch(await page.innerText("#modal"), /意见未生效/)
  if (fault === "committed" || fault === "direct") {
    assert.match(await page.innerText("#dialogTitle"), /WK-43/)
    await page.click('#modal [data-do="later"]')
    await page.waitForSelector("#modal", { state: "hidden" })
    assert.equal(
      await page.evaluate(() => window.writes.at(-1).decision.target),
      "WK-43",
    )
  } else if (fault === "refused") {
    assert.match(await page.innerText("#dialogTitle"), /WK-42/)
    assert.match(await page.innerText("#modal [role=alert]"), /保留原选择/)
  } else {
    assert.match(await page.innerText("#modal [role=alert]"), /未知/)
    assert.equal(
      await page
        .locator('#modal [data-do="later"], #modal [data-do="reject"]')
        .count(),
      0,
    )
    await page.keyboard.press("Escape")
    assert.equal(await page.isVisible("#retry"), false)
    await page.fill("#draft", "继续保留，不自动写入")
    await page.evaluate(async () => {
      await window.localBridge.pick(1)
      await window.localBridge.decide("later", "")
      await window.finishWork(true)
    })
    assert.deepEqual(await page.evaluate(() => window.trace), trace)
    assert.match(await page.innerText("#saveState"), /未知/)
    assert.equal(await page.inputValue("#draft"), "继续保留，不自动写入")
    assert.equal(
      await page.evaluate(() => window.writes.some((w) => w.decision)),
      false,
    )
  }
  console.log("PASS selection receipt", fault)
}

async function run() {
  const check = (test) =>
    withPage(
      chromium,
      async (page) => {
        page.setDefaultTimeout(5000)
        await test(page)
      },
      { channel: "chrome", viewport: { width: 820, height: 720 } },
    )
  for (const fault of [
    "direct",
    "direct-source",
    "direct-account",
    "read-source",
    "read-account",
    "committed",
    "before",
    "offline",
    "target",
    "revision",
    "scene",
    "decision",
    "refused",
  ])
    await check((page) => selectionReceipt(page, fault))
  await check(draftReceipt)
  for (const fault of [
    "committed",
    "before",
    "offline",
    "selection",
    "target",
    "version",
    "revision",
    "scene",
    "draft",
    "decision",
    "projection",
  ])
    await check((page) => lostReceipt(page, fault))
  for (const action of ["reject", "later"])
    await check((page) => historicalDecision(page, action))
}
module.exports = run
