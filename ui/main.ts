type Anchor = {
  start: number
  end: number
  direction: "forward" | "backward" | "none"
  scroll: number
}
type Scene = {
  material: string
  version: string
  focus: "paper" | "draft"
  paper: Anchor
  draft: string
  note: Anchor
}
type Evidence = {
  target: string
  version: string
  event: string
  title: string
  evidence: string
  time: string
}
type Choice = Pick<Evidence, "target" | "version" | "event"> & {
  action: "return" | "defer"
  reason: string
}
type Snapshot = {
  scene: Scene
  report: Evidence
  decision: Choice | null
  revision: number
  paper: string
}
interface Window {
  __TAURI__: { core: { invoke<T>(cmd: string, args?: unknown): Promise<T> } }
  finishWork: (quit: boolean) => Promise<void>
}
const field = (id: string) => document.getElementById(id) as HTMLTextAreaElement
const button = (id: string) => document.getElementById(id) as HTMLButtonElement
const text = (id: string, value: string) => {
  document.getElementById(id)!.textContent = value
}
const paper = field("paper"),
  draft = field("draft"),
  director = button("director")
const panel = document.querySelector("dialog")!
const localNotice = "只记录在本机，不会发送给前端。"
const anchor = (el: HTMLTextAreaElement): Anchor => ({
  start: el.selectionStart,
  end: el.selectionEnd,
  direction: el.selectionDirection,
  scroll: Math.max(0, Math.round(el.scrollTop)),
})
function restore(el: HTMLTextAreaElement, a: Anchor) {
  el.setSelectionRange(a.start, a.end, a.direction)
  el.scrollTop = a.scroll
}
function failure() {
  text("status", "未保存，请保留此窗口并核对档案")
  document.getElementById("status")!.dataset.error = ""
  text("notice", "本地保存失败，请先保留草稿。")
}
async function run() {
  const invoke = window.__TAURI__.core.invoke
  const state = await invoke<Snapshot>("read")
  let report = state.report
  const pick = document.getElementById("pick") as HTMLSelectElement
  paper.value = state.paper
  draft.value = state.scene.draft
  draft.disabled = director.disabled = false
  let active = state.scene.focus
  let composing = false,
    busy = false,
    failed = false
  let queue = Promise.resolve()
  let pending = ""
  const capture = (): Scene => ({
    material: state.scene.material,
    version: state.scene.version,
    focus: active,
    paper: anchor(paper),
    draft: draft.value,
    note: anchor(draft),
  })
  function save(decision: Choice | null = null) {
    if (failed || composing) return queue
    const scene = capture()
    const key = JSON.stringify(scene)
    if (key === pending && !decision) return queue
    pending = key
    text("status", "正在保存…")
    queue = queue
      .then(async () => {
        if (failed) return
        state.revision = await invoke<number>("save", {
          change: { expected: state.revision, scene, decision },
        })
        if (decision) state.decision = decision
        if (key === pending) text("status", "已存本机")
      })
      .catch(() => {
        failed = true
        failure()
        document.getElementById("recovery")!.hidden = false
      })
    return queue
  }
  function render() {
    const last = state.decision
    const label = last?.action === "defer" ? "已暂缓" : "已退回"
    const task = report.event === "design-c" ? "前端" : "输入法"
    pick.value = report.event
    text("hint", task + (last ? " · " + label : "交付待查看"))
    text("last", last ? label + (last.reason ? "　" + last.reason : "") : "")
    text(
      "source",
      "Work / " + task + "　" + report.target + "　" + report.version + " 版",
    )
    text("question", report.title)
    text("evidence", report.evidence)
    text("time", "手选报告　" + report.event + "　" + report.time)
  }
  function resume(scene: Scene) {
    active = scene.focus
    field(active).focus({ preventScroll: true })
    restore(paper, scene.paper)
    restore(draft, scene.note)
  }
  render()
  text("status", "已存本机")
  resume(state.scene)
  // IPC object key order need not match the editor's serialization.
  pending = JSON.stringify(capture())
  let point = state.scene
  for (const el of [paper, draft]) {
    for (const name of [
      "select",
      "selectionchange",
      "keyup",
      "pointerup",
      "scroll",
      "input",
      "focus",
      "blur",
    ]) {
      el.addEventListener(name, () => {
        if (panel.open || busy) return
        if (name === "focus") active = el === draft ? "draft" : "paper"
        void save()
      })
    }
  }
  draft.addEventListener("compositionstart", () => {
    composing = true
  })
  draft.addEventListener("compositionend", () => {
    composing = false
    void save()
  })
  director.onclick = () => {
    if (composing || busy || panel.open) return
    point = capture()
    void save()
    text("notice", failed ? "本地保存失败，请先保留草稿。" : localNotice)
    panel.showModal()
  }
  pick.onchange = async () => {
    if (busy || failed) {
      pick.value = report.event
      return
    }
    if (field("reason").value.trim()) {
      pick.value = report.event
      text("notice", "先记录或清空这份意见，再换交付。")
      return
    }
    busy = pick.disabled = true
    try {
      await queue
      if (failed) return
      const selected = await invoke<Snapshot>("select_report", {
        expected: state.revision,
        event: pick.value,
      })
      state.revision = selected.revision
      state.decision = selected.decision
      report = selected.report
      render()
      returnToScene()
    } catch {
      pick.value = report.event
      text("notice", "没有换选，请核对材料版本。")
    } finally {
      busy = pick.disabled = false
    }
  }
  function returnToScene() {
    panel.close()
    resume(point)
  }
  document.addEventListener("keydown", (e) => {
    if (!e.isComposing && e.metaKey && e.key === ".") {
      e.preventDefault()
      director.click()
    }
  })
  async function closePanel(action?: Choice["action"]) {
    if (busy) return
    busy = true
    if (action) {
      const { target, event, version } = report
      await save({
        target,
        event,
        version,
        action,
        reason: field("reason").value.trim(),
      })
      if (failed) {
        busy = false
        return
      }
      field("reason").value = ""
      render()
    }
    returnToScene()
    busy = false
  }
  panel.oncancel = (e) => {
    e.preventDefault()
    void closePanel()
  }
  button("back").onclick = () => closePanel()
  button("return").onclick = () => closePanel("return")
  button("defer").onclick = () => closePanel("defer")
  button("retry").onclick = async () => {
    if (!failed || composing) return
    failed = false
    pending = ""
    delete document.getElementById("status")!.dataset.error
    document.getElementById("recovery")!.hidden = true
    await save()
  }
  button("discard").onclick = () => {
    if (failed) void invoke("finish", { quit: true })
  }
  window.finishWork = async (quit) => {
    if (composing) {
      text("status", "请先完成组字")
      return
    }
    if (busy) {
      text("status", "请在保存结束后再退出")
      return
    }
    // A final selection or input can arrive while the previous IPC is pending.
    do {
      await save()
    } while (!failed && !composing && pending !== JSON.stringify(capture()))
    if (!failed && !composing && !busy) await invoke("finish", { quit })
  }
  document.body.dataset.ready = "yes"
}
run().catch(failure)
