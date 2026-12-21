import { contextBridge, ipcRenderer } from 'electron'
import type { Bridge } from './contract'

contextBridge.exposeInMainWorld('work', {
  read: () => ipcRenderer.invoke('delivery:read'),
  save: change => ipcRenderer.invoke('draft:save', change)
} satisfies Bridge)

const mode = process.argv.find(arg => arg.startsWith('--work-probe='))?.split('=')[1]
if (mode) {
  contextBridge.exposeInMainWorld('workMode', mode)
  contextBridge.exposeInMainWorld('notifyTest', (event: string) => ipcRenderer.send('test:report', event))
}
