// Hidden, read-only lifecycle probe. The page has no execution or socket API.
const { invoke } = window.__TAURI__.core
invoke('snapshot').then(async state => {
  const output = document.querySelector('output')
  output.textContent = JSON.stringify(state)
  if (output.offsetWidth) await invoke('rendered', { state: JSON.parse(output.textContent) })
})
