import { contextBridge, ipcRenderer } from 'electron'
import type { Bridge } from './contract'

contextBridge.exposeInMainWorld('work', {
  read: () => ipcRenderer.invoke('delivery:read'),
  save: change => ipcRenderer.invoke('draft:save', change)
} satisfies Bridge)
