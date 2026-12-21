import assert from 'node:assert/strict'
import { execFile } from 'node:child_process'
import { promisify } from 'node:util'
import { once } from 'node:events'
import { mkdirSync, mkdtempSync, rmSync } from 'node:fs'
import { basename, resolve } from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import test from 'node:test'
import { _electron } from 'playwright-core'

test('退出后从独立 SQLite 文件恢复，主进程拒绝越权和迟到的写入', { timeout: 60000 }, async t => {
  mkdirSync('.local', { recursive: true })
  const profile = mkdtempSync(resolve('.local/check-'))
  let active
  t.after(async () => {
    if (active) await active.close()
    rmSync(profile, { recursive: true, force: true })
  })
  const draft = "如果两个会话都在等……\n先看 C 的回车验证 '？"
  const executablePath = process.env.PACKAGED
  const env = { ...process.env, WORK_A_PROFILE: basename(profile) }
  const args = executablePath ? [] : ['.']
  async function open() {
    const app = await _electron.launch({
      chromiumSandbox: true,
      executablePath, args, env,
      timeout: 15000
    })
    active = app
    assert.equal(await app.evaluate(({ app }) => app.getPath('userData')), profile)
    const page = await app.firstWindow()
    const field = page.getByRole('textbox')
    await field.waitFor({ timeout: 8000 })
    await page.locator("textarea:focus").waitFor({ timeout: 3000 })
    console.log('main', app.process().pid, await app.evaluate(() => process.versions.electron))
    return { app, page, field, pid: app.process().pid }
  }
  async function quit(app) {
    const exited = once(app.process(), 'exit')
    await app.close()
    active = undefined
    assert.deepEqual(await exited, [0, null])
  }
  const first = await open()
  assert.equal(await first.field.inputValue(), '')
  // The second launch must exit without taking ownership of the same profile.
  const binary = await first.app.evaluate(() => process.execPath)
  await promisify(execFile)(binary, args, { env, timeout: 8000 })
  assert.equal(first.app.process().exitCode, null)
  const cdp = await first.page.context().newCDPSession(first.page)
  await cdp.send('Input.imeSetComposition', { text: 'ru', selectionStart: 2, selectionEnd: 2 })
  await cdp.send('Input.insertText', { text: '如' })
  await first.field.press('Enter')
  assert.equal(await first.field.inputValue(), '如\n')
  await first.field.fill(draft)
  const lock = new DatabaseSync(resolve(profile, 'draft.sqlite'))
  try {
    lock.exec('BEGIN IMMEDIATE')
    await first.page.getByRole('button', { name: /保存草稿/ }).click()
    await first.page.getByText(/保存失败/).waitFor({ timeout: 3000 })
    assert.equal(await first.field.inputValue(), draft)
    assert.equal(lock.prepare('SELECT revision FROM delivery').get().revision, 0)
    lock.exec('ROLLBACK')
  } finally { lock.close() }
  await first.field.press('Meta+s')
  await first.page.getByText('已保存到本机').waitFor({ timeout: 3000 })
  await first.page.screenshot({ path: '.local/saved.png' })
  await quit(first.app)

  const db = new DatabaseSync(resolve(profile, 'draft.sqlite'), { readOnly: true })
  try {
    assert.deepEqual(db.prepare('SELECT draft, revision FROM delivery').all().map(r => ({...r})),
      [{ draft, revision: 1 }])
    assert.equal(db.prepare('PRAGMA integrity_check').get().integrity_check, 'ok')
  } finally { db.close() }

  const { app, page, field } = await open()
  assert.notEqual(app.process().pid, first.pid)
  assert.equal(await field.inputValue(), draft)
  assert.ok(await field.evaluate(el => el === document.activeElement))
  assert.deepEqual(await page.evaluate(() => [typeof window.require, typeof window.process,
    ...Object.keys(window.work).sort()]), ['undefined', 'undefined', 'read', 'save'])
  await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].setContentSize(360, 570))
  await page.getByRole('button', { name: '模拟非法写入' }).click()
  await page.getByText(/主进程已拒绝/).waitFor({ timeout: 3000 })
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth))
  await page.screenshot({ path: '.local/narrow.png' })
  const result = await page.evaluate(async () => {
    const api = window.work
    const before = await api.read()
    const save = { draft: '越权覆盖', revision: 1 }
    const replies = []
    for (const input of [null, { ...save, approved: true }, { ...save, draft: 3 },
      { ...save, draft: 'x'.repeat(4097) }, { ...save, revision: 0 }]) {
      replies.push((await api.save(input)).error)
    }
    return [replies, JSON.stringify(before) === JSON.stringify(await api.read())]
  })
  assert.deepEqual(result, [['invalid', 'invalid', 'invalid', 'invalid', 'stale'], true])
  const foreign = await app.evaluate(async ({ BrowserWindow, app }) => {
    const win = BrowserWindow.getAllWindows()[0]
    const preload = app.getAppPath() + '/dist/preload.cjs'
    const other = new BrowserWindow({ show: false, webPreferences: { preload, sandbox: true } })
    try {
      await other.loadURL(win.webContents.getURL())
      return await other.webContents.executeJavaScript(
        "window.work.save({draft:'来自另一个窗口', revision:1})")
    } finally { other.destroy() }
  })
  assert.deepEqual(foreign, { error: 'sender' })
  assert.equal((await page.evaluate(() => window.work.read())).value.draft, draft)
  await quit(app)
})
