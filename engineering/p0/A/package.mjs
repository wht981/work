import { execFileSync } from 'node:child_process'
import { copyFileSync, mkdirSync, rmSync, writeFileSync } from 'node:fs'
import { dirname, resolve } from 'node:path'
import electron from 'electron'

if (process.platform !== 'darwin') throw new Error('This local bundle requires macOS')
const source = resolve(dirname(electron), '../..')
const bundle = resolve('out/Work A.app')
const resources = resolve(bundle, 'Contents/Resources')
mkdirSync('out', { recursive: true })
execFileSync('ditto', [source, bundle])
rmSync(resolve(resources, 'default_app.asar'), { force: true })
mkdirSync(resolve(resources, 'app/dist'), { recursive: true })
for (const file of ['main.cjs', 'preload.cjs', 'index.html', 'ui.js', 'ui.css']) {
  copyFileSync(resolve('dist', file), resolve(resources, 'app/dist', file))
}
writeFileSync(resolve(resources, 'app/package.json'), JSON.stringify({
  name: 'work-p0-a', version: '0.1.0', main: 'dist/main.cjs'
}))
console.log(resolve(bundle, 'Contents/MacOS/Electron'))
