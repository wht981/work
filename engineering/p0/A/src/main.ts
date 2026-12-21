import schema from './schema.sql'
import { app, BrowserWindow, ipcMain, session, type IpcMainInvokeEvent } from 'electron'
import { mkdirSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { pathToFileURL } from 'node:url'
import { openStore } from './store'

// The local macOS bundle keeps its profile beside out/, even with the stock Electron executable.
const bundled = app.getAppPath() === join(process.resourcesPath, 'app')
const root = bundled ? resolve(process.resourcesPath, '../../../..') : app.getAppPath()
const name = process.env.WORK_A_PROFILE || 'manual'
if (!/^(manual|check-[a-zA-Z0-9]+)$/.test(name)) throw new Error('Invalid test profile')
const testing = name !== 'manual'
if (process.env.WORK_QUIET && !testing) throw new Error('Missing test profile')
if (testing && process.platform === 'darwin') app.setActivationPolicy('prohibited')
const mode = testing ? process.env.WORK_A_MODE : undefined
const profile = join(root, '.local', name)
mkdirSync(profile, { recursive: true, mode: 0o700 })
app.setPath('userData', profile)
app.setPath('sessionData', profile)
app.setPath('temp', profile)
app.setPath('crashDumps', join(profile, 'crashes'))
app.setAppLogsPath(join(profile, 'logs'))

if (!app.requestSingleInstanceLock()) app.quit()
else app.whenReady().then(async () => {
  const page = join(__dirname, 'index.html')

  const win = new BrowserWindow({
    show: false, focusable: !testing,
    width: mode === 'reopen' ? 360 : 590, height: 548, useContentSize: true, minWidth: 360, minHeight: 500,
    backgroundColor: '#f7f9fc',
    webPreferences: {
      additionalArguments: mode ? ['--work-probe=' + mode] : [],
      preload: join(__dirname, 'preload.cjs'), nodeIntegration: false,
      sandbox: true, contextIsolation: true, webviewTag: false
    }
  })
  if (testing) {
    const unexpected = () => { win.hide(); app.exit(2) }
    win.on('show', unexpected)
    win.on('focus', unexpected)
    if (mode) ipcMain.on('test:report', (e, event) => {
      if (e.sender !== win.webContents || !['ready', 'done', 'failed'].includes(event)) return
      console.log('WORK ' + event)
      if (event !== 'ready') {
        process.exitCode = event === 'done' ? 0 : 1
        app.quit()
      }
    })
  }
  app.on('second-instance', () => {
    if (name === 'manual') {
      win.show()
      win.focus()
    }
  })
  win.webContents.setWindowOpenHandler(() => ({ action: 'deny' }))
  win.webContents.on('will-navigate', event => event.preventDefault())
  session.defaultSession.setPermissionRequestHandler((_contents, _permission, cb) => cb(false))
  session.defaultSession.setPermissionCheckHandler(() => false)
  session.defaultSession.webRequest.onBeforeRequest({ urls: ['http://*/*', 'https://*/*'] },
    (_details, cb) => cb({ cancel: true }))

  let store: ReturnType<typeof openStore> | undefined
  function handle(event: IpcMainInvokeEvent, action: 'read' | 'save', input?: unknown) {
    if (event.sender !== win.webContents || event.senderFrame !== win.webContents.mainFrame ||
        event.senderFrame.url !== pathToFileURL(page).href) return { error: 'sender' }
    try {
      store ??= openStore(join(profile, 'draft.sqlite'), schema)
      return action === 'read' ? store.read() : store.save(input)
    } catch {
      return { error: 'storage' }
    }
  }
  ipcMain.handle('delivery:read', e => handle(e, 'read'))
  ipcMain.handle('draft:save', (e, input) => handle(e, 'save', input))
  app.on('will-quit', () => store?.close())
  app.on('window-all-closed', () => app.quit())
  await win.loadFile(page)
  if (!testing) win.show()
})
