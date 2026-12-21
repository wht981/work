// Pass the module's Playwright chromium/firefox/webkit. No persistent profile.
async function withPage(engine, check, { viewport, channel } = {}) {
  const browser = await engine.launch({ headless: true, channel })
  try {
    const context = await browser.newContext({
      viewport, acceptDownloads: false, permissions: [], serviceWorkers: 'block'
    })
    try {
      return await check(await context.newPage())
    } finally {
      await context.close()
    }
  } finally {
    await browser.close()
  }
}

module.exports = { withPage }
