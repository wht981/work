// Explicit local comparison only. Never promote or replace a screenshot.
const { strict: assert } = require("node:assert")
const { execFileSync } = require("node:child_process")
const { mkdtempSync, writeFileSync, mkdirSync } = require("node:fs")
const { join } = require("node:path")
const { pathToFileURL } = require("node:url")
const { tmpdir } = require("node:os")
const { chromium } = require("playwright-core")
const { withPage } = require("../../tools/quiet/web.cjs")
const pins = require("./sources.json")
const git = (...args) => execFileSync("git", ["--no-lazy-fetch", ...args])
const output = mkdtempSync(join(tmpdir(), "work-sidebar-"))
const layouts = {9: "p0-d-experience", 23: "d-task", 24: "d-project-files"}

function snapshot(which) {
  const base = join(output, which)
  for (const [issue, folder] of Object.entries(layouts)) {
    const { sha, root, branch } = pins[issue]
    const ref = which === "pin" ? sha : git("rev-parse", "--verify", "refs/heads/" + branch).toString().trim()
    assert.match(ref, /^[a-f0-9]{40}$/)
    const dest = join(base, folder, "work", root)
    mkdirSync(dest, { recursive: true })
    const paths = issue === "9" ? ["workspace", "collab/chat.js"] :
      [issue === "23" ? "task-row.js" : "project-row.js"]
    const names = git("ls-tree", "-r", "--name-only", ref + ":" + root.slice(0,-1), "--", ...paths)
      .toString().trim().split("\n")
    for (const name of names) {
      if (!/^(workspace\/|collab\/)?[\w.-]+\.(html|css|js)$/.test(name)) continue
      const file = join(dest, name)
      mkdirSync(require("node:path").dirname(file), { recursive: true })
      writeFileSync(file, git("show", ref + ":" + root + name), { flag: "wx" })
    }
    console.log(which, issue, ref)
  }
  return pathToFileURL(join(base, layouts[9], "work", pins[9].root, "workspace/trial.html")).href
}

async function compare(page, urls, width) {
  const errors = []
  page.on("pageerror", e => errors.push(e.message))
  page.setDefaultTimeout(7000)
  await page.route("**/*", route => {
    const url = route.request().url()
    if (url.startsWith(pathToFileURL(output).href + "/")) return route.continue()
    errors.push(url)
    return route.abort()
  })
  await page.emulateMedia({ reducedMotion: "reduce", colorScheme: "light" })
  const shots = []
  for (const [label,url] of Object.entries(urls)) {
    await page.goto(url)
    if (width < 781) await page.locator("#showRail").click()
    await page.locator("#sessionTab").click()
    const area = page.locator("#project-1")
    await area.waitFor({state:"visible"})
    assert.equal(await area.locator(":scope > .chatLine").count(), 6)
    await page.mouse.move(width-1, 1)
    await page.evaluate(() => document.fonts.ready)
    assert(await area.evaluate(el => el.scrollWidth <= el.clientWidth + 1 &&
      document.documentElement.scrollWidth <= innerWidth + 1))
    const png = await area.screenshot({animations: "disabled", caret: "hide", scale:"css"})
    writeFileSync(join(output, width + "-" + label + ".png"), png, {flag:"wx"})
    shots.push(png)
  }
  assert.deepEqual(errors, [])
  await page.goto("about:blank")
  // Chromium sometimes differs by one shade on ten rounded-corner pixels.
  const diff = await page.evaluate(async urls => {
    const [a,b] = await Promise.all(urls.map(async url => {
      const image = new Image()
      image.src = url
      await image.decode()
      const canvas = document.createElement("canvas")
      canvas.width = image.width
      canvas.height = image.height
      const ctx = canvas.getContext("2d")
      ctx.drawImage(image, 0, 0)
      return ctx.getImageData(0,0,image.width,image.height)
    }))
    if (a.width !== b.width || a.height !== b.height) return { resized:true }
    let pixels = 0, max = 0
    for (let i = 0; i < a.data.length; i += 4) {
      let delta = 0
      for (let j = i; j < i + 4; j++) delta = Math.max(delta,Math.abs(a.data[j]-b.data[j]))
      if (delta) pixels++
      max = Math.max(max,delta)
    }
    return {pixels,max}
  }, shots.map(png => "data:image/png;base64," + png.toString("base64")))
  console.log("pixel differences", diff)
  assert(!diff.resized && diff.max <= 1 && diff.pixels <= 32, "列表局部有差异，请核对 " + width)
  console.log("PASS", width, "project-1 only")
}

;(async () => {
  console.log("技术对照，非本人验收",output)
  const urls = {pin:snapshot("pin"), head:snapshot("head")}
  for (const [width,height] of [[1240,820],[390,740],[320,568]]) {
    await withPage(chromium, async page => {
      console.log(process.platform, page.context().browser().version())
      await compare(page, urls, width)
    }, { channel: "chrome", viewport:{width,height} })
  }
})().catch(e=>{console.error(e);process.exitCode=1})
