import { invoke } from '@tauri-apps/api/core'
import type { Bridge } from './contract'

window.work = Object.freeze<Bridge>({
  read: () => invoke('read'),
  save: change => invoke('save', { change })
})
if (window.workMode) window.notifyTest = event => invoke('report', { event })
