// Compile a v1 caller with the current definitions, including the original
// scene-only save shape. This file is never bundled with the WebView.
export {}
type Commands = WorkIPC.DesktopCommands
declare function invoke<K extends keyof Commands>(
  cmd: K,
  args: Commands[K][0],
): Promise<Commands[K][1]>
async function roundTrip() {
  const start = await invoke("read", undefined)
  const protocol: 1 = start.protocol
  const selected = await invoke("select_report", {
    expected: start.revision,
    event: "design-c",
  })
  const change = { expected: selected.revision, scene: selected.scene }
  const revision: number = await invoke("save", { change })
  // @ts-expect-error A renderer cannot authorize execution.
  await invoke("save", { change: { ...change, grant: true } })
  // @ts-expect-error The command accepts a named object, not a bare change.
  await invoke("save", change)
  // @ts-expect-error Dispatch is not part of the local handoff.
  await invoke("dispatch", {})
  await invoke("finish", { quit: true })
  return { protocol, revision, evidence: selected.report.evidence }
}
void roundTrip

// Real v1 wire codes remain command-specific.
const stale: WorkIPC.DesktopErrors["select_report"] = "stale selection"
// @ts-expect-error Selecting a report cannot return a window-hiding failure.
const wrong: WorkIPC.DesktopErrors["select_report"] = "hide"
void [stale, wrong]
