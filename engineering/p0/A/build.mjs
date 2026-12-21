import { build } from 'esbuild'
import { copyFile, mkdir, readFile, writeFile } from 'node:fs/promises'

await mkdir('dist', { recursive: true })
await Promise.all([
  build({ entryPoints: ['src/main.ts', 'src/preload.ts'], outdir: 'dist',
    bundle: true, loader: { '.sql': 'text' }, platform: 'node', external: ['electron'], outExtension: { '.js': '.cjs' } }),
  build({ entryPoints: ['src/ui.tsx'], bundle: true, minify: true, outdir: 'dist' }),
  copyFile('src/index.html', 'dist/index.html')
])

// Both packages ship the same React bundle. Only the Tauri bridge and CSP differ.
await mkdir('dist/web', { recursive: true })
await build({ entryPoints: ['src/tauri.ts'], bundle: true, minify: true, outdir: 'dist/web' })
for (const file of ['ui.css', 'ui.js']) await copyFile('dist/' + file, 'dist/web/' + file)
const html = await readFile('dist/index.html', 'utf8')
await writeFile('dist/web/index.html', html
  .replace("default-src 'none';", "default-src 'none'; connect-src ipc: http://ipc.localhost;")
  .replace('<script defer', '<script defer src="tauri.js"></script><script defer'))
