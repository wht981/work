import { build } from 'esbuild'
import { copyFile, mkdir } from 'node:fs/promises'

await mkdir('dist', { recursive: true })
await Promise.all([
  build({ entryPoints: ['src/main.ts', 'src/preload.ts'], outdir: 'dist',
    bundle: true, platform: 'node', external: ['electron'], outExtension: { '.js': '.cjs' } }),
  build({ entryPoints: ['src/ui.tsx'], bundle: true, minify: true, outdir: 'dist' }),
  copyFile('src/index.html', 'dist/index.html')
])
