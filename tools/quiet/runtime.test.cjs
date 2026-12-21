const { test } = require('node:test')
const assert = require('node:assert/strict')
const { EventEmitter } = require('node:events')
const { mkdtempSync, rmSync } = require('node:fs')
const { tmpdir } = require('node:os')
const { join } = require('node:path')
const { withPage } = require('./web.cjs')
const { hiddenWindow, prepareDesktop } = require('./electron.cjs')

test('headless browser and independent context close even on assertion failure', async () => {
  const closed = []
  const engine = {
    async launch(options) {
      assert.equal(options.headless, true)
      return {
        async newContext(context) {
          assert.deepEqual(context.permissions, [])
          assert.equal(context.acceptDownloads, false)
          return { newPage: () => ({}), close: () => closed.push('context') }
        },
        close: () => closed.push('browser')
      }
    }
  }
  await assert.rejects(withPage(engine, () => { throw Error('assertion') }), /assertion/)
  assert.deepEqual(closed, ['context', 'browser'])
})

test('desktop guard rejects preview and fails on unexpected native focus', t => {
  const root = mkdtempSync(join(tmpdir(), 'work-guard-'))
  t.after(() => rmSync(root, { recursive: true, force: true }))
  const paths = {}
  const app = Object.assign(new EventEmitter(), {
    setActivationPolicy: value => assert.equal(value, 'accessory'),
    setPath: (key, value) => { paths[key] = value },
    setAppLogsPath: value => { paths.logs = value },
    exit: code => { app.exitCode = code }
  })
  const env = process.env
  process.env = { ...env, WORK_QUIET: '1', WORK_TEST_ROOT: root, WORK_PREVIEW: '1' }
  t.after(() => { process.env = env })
  assert.throws(() => prepareDesktop(app), /isolated/)
  delete process.env.WORK_PREVIEW
  prepareDesktop(app)
  assert.equal(paths.userData, join(root, 'electron'))
  assert.equal(paths.userData, paths.sessionData)
  class Window extends EventEmitter {
    constructor(options) { super(); this.options = options }
    hide() { this.hidden = true }
  }
  const win = hiddenWindow(Window, { show: true, focusable: true, skipTaskbar: false })
  assert.deepEqual(win.options, { show: false, focusable: false, skipTaskbar: true })
  app.emit('browser-window-created', {}, win)
  win.emit('focus')
  assert.equal(win.hidden, true)
  assert.equal(app.exitCode, 1)
})
