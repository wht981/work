// Call synchronously before app.whenReady() and the single-instance lock.
const { isAbsolute, join } = require('node:path')
const { mkdirSync } = require('node:fs')

function prepareDesktop(app) {
  const root = process.env.WORK_TEST_ROOT
  if (process.env.WORK_QUIET !== '1' || !root || !isAbsolute(root) || process.env.WORK_PREVIEW) {
    throw new Error('Missing isolated test environment. Use tools/quiet/run.py.')
  }
  if (process.platform === 'darwin') app.setActivationPolicy('accessory')
  const profile = join(root, 'electron')
  mkdirSync(profile, { recursive: true, mode: 0o700 })
  for (const key of ['userData', 'sessionData', 'temp']) app.setPath(key, profile)
  app.setPath('crashDumps', join(profile, 'crashes'))
  app.setAppLogsPath(join(profile, 'logs'))
  app.on('browser-window-created', (_, win) => {
    for (const event of ['show', 'focus']) {
      win.on(event, () => {
        win.hide()
        console.error('Quiet window violation:', event)
        app.exit(1)
      })
    }
  })
}

function hiddenWindow(BrowserWindow, options = {}) {
  return new BrowserWindow({
    show: false, focusable: false, skipTaskbar: true,
    ...Object.fromEntries(Object.entries(options).filter(([key]) =>
      !['show', 'focusable', 'skipTaskbar'].includes(key)))
  })
}

module.exports = { prepareDesktop, hiddenWindow }
