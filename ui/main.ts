// The D13 scripts own navigation, the editor, the queue and the detail sheet.
// This bridge owns just the SQLite-backed paper session and report choices.
interface WorkspaceSession {
  id: number
  draft: string
  range: [number, number, string]
  scroll: number
}
declare const HANDOFF_ID: string
declare const draft: HTMLTextAreaElement,
  modal: HTMLDialogElement,
  view: { sid?: number }
declare const reports: { author: number }[]
declare const stack: {
  id?: string
  kind: string
  which: number
  version?: string
}[]
declare const composition: boolean
declare function task(id: string): {
  id: string
  links: number[]
  held: boolean
  report?: WorkIPC.Report
  stale: boolean
  review?: WorkIPC.Review
  item?: WorkIPC.ReviewItem
  status: number
  owner: number
  history: string[]
  body: string
}
declare function session(
  project: number,
  title: string,
  agent: number,
  client: string,
  time: string,
  question: string,
  answer: string,
): WorkspaceSession
declare function go(to: { sid: number; y: number }, history?: boolean): void
declare function render(): void
declare function showPage(): void
declare function closeModal(): void
declare function openDetail(id: string): void
declare function toast(message: string): void
declare const listDock: { deliver(items: { id: string }[]): void }
type Commands = WorkIPC.DesktopCommands
interface Window {
  __TAURI__: { core: { invoke<T>(command: string, args: unknown): Promise<T> } }
  finishWork: (quit: boolean) => Promise<void>
  localBridge: ReturnType<typeof connect>
}
function call<K extends keyof Commands>(command: K, args: Commands[K][0]) {
  return window.__TAURI__.core.invoke<Commands[K][1]>(command, args)
}
function connect(initial: WorkIPC.Reading) {
  const events = initial.review
    ? [initial.review.first.event, initial.review.second.event]
    : ["design-c", "ime-c"]
  const log = document.getElementById("log")!
  const footer = document.getElementById("saveState")!
  const recovery = document.getElementById("recovery")!
  const group = task(HANDOFF_ID)
  const reader = session(
    3,
    "点积为什么要缩放？",
    4,
    "Codex",
    "本机",
    "继续读上次的论文",
    initial.paper,
  )
  group.links.unshift(reader.id)
  const isPaper = () => view.sid === reader.id
  let scene = initial.scene,
    selected = initial.report,
    review: WorkIPC.Review | undefined = initial.review,
    revision = initial.revision
  let failed = false,
    busy = false,
    restoring = false
  let queue = Promise.resolve()
  const index = () => events.indexOf(selected.event)
  const heading = () => selected.target + "　Work · " + selected.version + " 版"
  const basis = () =>
    selected.title +
    " · " +
    selected.event +
    " · " +
    selected.time +
    " · 只记录在本机"
  const update = () => {
    group.report = selected
    group.review = review
    const item = review && (index() === 0 ? review.first : review.second)
    group.item = item
    group.stale = !item || item.stale
    group.status = review?.queue_pending ? 2 : 3
    group.owner = reports[index()].author
    group.held = item?.can_resume ?? false
    const decision = item?.decision
    group.body = !item
      ? "无法核实现行版本，仅供查阅。可继续写笔记。"
      : item.stale
        ? selected.version +
          " 版报告已过时，当前为 " +
          item.current_version +
          " 版。可继续写笔记或选择另一份交付。"
        : review?.all_returned
          ? "两份报告均已退回，等待重新交付。"
          : decision?.action === "return"
            ? "这份建议已退回，可查看另一份交付。"
            : "手选一份报告查看依据。暂缓或退回只对当前报告生效。"
    group.history = decision
      ? [
          selected.target +
            " · " +
            ({ defer: "已暂缓", return: "已退回", resume: "已恢复处理" }[
              decision.action
            ] ?? "已记录") +
            (decision.reason ? " · " + decision.reason : ""),
        ]
      : []
  }
  const paper = () => document.getElementById("paper")
  function syncReader() {
    reader.draft = scene.draft
    reader.range = [scene.note.start, scene.note.end, scene.note.direction]
    reader.scroll = scene.note.scroll
  }
  function status(msg: string) {
    if (isPaper()) footer.textContent = msg
  }
  function mount() {
    draft.maxLength = isPaper() ? 8192 : 524288
    const send = document.getElementById("send")!
    send.hidden = isPaper()
    recovery.hidden = !isPaper() || !failed
    footer.textContent = isPaper()
      ? failed
        ? "未保存，请保留草稿"
        : "已存本机 · 仅本地笔记"
      : "本地模拟 · 消息不会外发"
    if (!isPaper()) return
    const p = document.querySelector<HTMLElement>("#stream p")!
    p.id = "paper"
    p.tabIndex = 0
    p.setAttribute("aria-label", "论文正文")
    log.scrollTop = scene.paper.scroll
  }
  function resume() {
    if (!isPaper()) return false
    restoring = true
    const p = paper()!
    const a = scene.paper,
      n = scene.note
    if (draft.value !== scene.draft) draft.value = scene.draft
    if (scene.focus === "draft") draft.focus({ preventScroll: true })
    draft.setSelectionRange(
      n.start,
      n.end,
      n.direction === "backward"
        ? "backward"
        : n.direction === "forward"
          ? "forward"
          : "none",
    )
    draft.scrollTop = n.scroll
    if (scene.focus !== "draft") {
      p.focus({ preventScroll: true })
      const node = p.firstChild!
      const reverse = a.direction === "backward"
      getSelection()?.setBaseAndExtent(
        node,
        reverse ? a.end : a.start,
        node,
        reverse ? a.start : a.end,
      )
    }
    log.scrollTop = a.scroll
    restoring = false
    return true
  }
  function capture() {
    // During dialog.close() focus returns before the saved textarea range is restored.
    if (!isPaper() || restoring || composition || modal.open || stack.length)
      return
    const selection = getSelection()
    const node = paper()?.firstChild
    let anchor = scene.paper
    if (
      node &&
      selection?.anchorNode === node &&
      selection.focusNode === node
    ) {
      const a = selection.anchorOffset,
        b = selection.focusOffset
      anchor = {
        ...anchor,
        start: Math.min(a, b),
        end: Math.max(a, b),
        direction: a > b ? "backward" : a === b ? "none" : "forward",
      }
    }
    const focus =
      document.activeElement === draft
        ? "draft"
        : document.activeElement === paper()
          ? "paper"
          : scene.focus
    scene = {
      ...scene,
      focus,
      paper: { ...anchor, scroll: Math.max(0, Math.round(log.scrollTop)) },
      draft: draft.value,
      note: {
        start: draft.selectionStart,
        end: draft.selectionEnd,
        direction: draft.selectionDirection,
        scroll: Math.max(0, Math.round(draft.scrollTop)),
      },
    }
    syncReader()
  }
  let last = JSON.stringify(scene)
  function failure() {
    failed = true
    status("未保存，请保留草稿并核对修订")
    recovery.hidden = !isPaper()
    toast("保存失败，未覆盖原记录")
    if (modal.open) {
      const warning = document.createElement("p")
      warning.role = "alert"
      warning.textContent = "写入失败，意见未生效。请保留文字后返回。"
      modal.querySelector(".body")?.prepend(warning)
    }
  }
  function checkpoint(choice: WorkIPC.Decision | null = null) {
    if (composition || restoring) return queue
    // Continue tracking unsaved edits across D13 session changes after a rejected write.
    capture()
    if (failed) return queue
    const snapshot = scene
    const key = JSON.stringify(snapshot)
    if (!choice && key === last) return queue
    last = key
    status("正在保存…")
    queue = queue
      .then(async () => {
        if (failed) return
        const next = await call("save", {
          change: { expected: revision, scene: snapshot, decision: choice },
        })
        if (next !== revision + 1) throw Error("revision")
        revision = next
        if (choice) {
          // v1 save returns only a revision. Read back the committed core
          // projection, never calculate the next decision in the renderer.
          const actual = await call("read", undefined).catch(() => null)
          if (
            !actual ||
            actual.revision !== revision ||
            actual.report.event !== selected.event
          ) {
            // The write succeeded. Do not retry it or offer stale actions.
            review = undefined
          } else {
            review = actual.review
            selected = actual.report
          }
        }
        if (key === last) status("已存本机 · 仅本地笔记")
      })
      .catch(failure)
    return queue
  }
  async function pick(which: number) {
    if (busy || failed || !review || !events[which] || index() === which) return
    const page = stack.at(-1)!
    busy = true
    try {
      await checkpoint()
      if (failed) return
      const next = await call("select_report", {
        expected: revision,
        event: events[which],
      })
      if (next.report.event !== events[which] || next.revision !== revision + 1)
        throw Error("selection")
      revision = next.revision
      selected = next.report
      review = next.review
      update()
      render()
      if (modal.open && page === stack.at(-1)) {
        page.which = which
        showPage()
        modal
          .querySelector<HTMLButtonElement>(".report.active")
          ?.focus({ preventScroll: true })
      } else {
        resume()
      }
    } catch {
      // A refused selection leaves the old revision and draft usable. Never
      // retry the switch or apply a decision to an unconfirmed target.
      try {
        const actual = await call("read", undefined)
        if (
          actual.revision !== revision ||
          actual.report.event !== selected.event
        )
          throw Error("unconfirmed selection")
        const warning = document.createElement("p")
        warning.role = "alert"
        warning.textContent = "这份报告已过时或不可用，仍保留原选择。"
        if (!modal.querySelector('[role="alert"]'))
          modal.querySelector(".body")?.prepend(warning)
      } catch {
        failure()
      }
    } finally {
      busy = false
    }
  }
  async function decide(action: string, reason: string) {
    if (
      group.stale ||
      busy ||
      failed ||
      composition ||
      !["later", "reject"].includes(action)
    )
      return
    const { target, version, event } = selected
    const item = group.item
    if (!item) return
    const kind =
      action === "reject"
        ? item.can_return
          ? "return"
          : null
        : item.can_resume
          ? "resume"
          : item.can_defer
            ? "defer"
            : null
    if (!kind) return
    busy = true
    await checkpoint({ target, version, event, action: kind, reason })
    busy = false
    if (failed) return
    update()
    if (modal.open) closeModal()
    render()
    resume()
    toast(
      !review
        ? "决定已保存，读回失败。请重开核对。"
        : (group.history[0] ?? "已恢复处理"),
    )
  }
  // Keep a pending report switch from changing the target of an open feedback form.
  document.addEventListener(
    "click",
    (e) => {
      if (busy && (e.target as Element).closest("dialog,#rail"))
        e.stopImmediatePropagation()
    },
    true,
  )
  modal.addEventListener(
    "cancel",
    (e) => {
      if (busy) {
        e.preventDefault()
        e.stopImmediatePropagation()
      }
    },
    true,
  )
  for (const el of [draft, log]) {
    for (const name of [
      "input",
      "keyup",
      "select",
      "pointerup",
      "focusin",
      "scroll",
      "blur",
    ]) {
      el.addEventListener(name, () => {
        if (isPaper() && !modal.open) void checkpoint()
      })
    }
  }
  document.addEventListener("selectionchange", () => {
    if (isPaper() && !modal.open) void checkpoint()
  })
  document.addEventListener("compositionend", () => {
    if (isPaper()) void checkpoint()
  })
  document.addEventListener("keydown", (e) => {
    if (
      e.metaKey &&
      e.key === "." &&
      !e.isComposing &&
      !composition &&
      !busy &&
      !modal.open
    ) {
      e.preventDefault()
      openDetail(group.id)
    }
  })
  document.getElementById("retry")!.onclick = () => {
    failed = false
    last = ""
    recovery.hidden = true
    void checkpoint()
  }
  document.getElementById("discard")!.onclick = () => {
    if (failed) void call("finish", { quit: true })
  }
  window.finishWork = async (quit) => {
    if (composition || busy) {
      toast("请先完成输入或等待保存")
      return
    }
    do {
      const pending = checkpoint()
      await pending
      if (queue === pending) break
    } while (!failed)
    if (failed && !isPaper()) {
      if (modal.open) closeModal()
      go({ sid: reader.id, y: scene.paper.scroll })
      toast("论文笔记尚未保存，请先核对草稿")
    }
    if (!failed && !busy && !composition) await call("finish", { quit })
  }
  function start() {
    syncReader()
    update()
    document.body.inert = false
    go({ sid: reader.id, y: scene.paper.scroll }, false)
    if (group.item?.pending) listDock.deliver([group])
    document.body.dataset.ready = "yes"
  }
  return {
    isPaper,
    checkpoint,
    mount,
    resume,
    pick,
    decide,
    heading,
    basis,
    index,
    start,
  }
}
call("read", undefined)
  .then((result) => {
    if (
      result.protocol !== 1 ||
      (result.review &&
        ![result.review.first.event, result.review.second.event].includes(
          result.report.event,
        )) ||
      result.scene.material !== "paper:scale" ||
      result.scene.version !== "1"
    )
      throw Error("incompatible")
    window.localBridge = connect(result)
    window.localBridge.start()
  })
  .catch(() => {
    document.body.inert = true
    document.body.dataset.ready = "error"
    document.body.textContent =
      "无法读取本机交接。请核对应用版本和档案，未写入任何内容。"
  })
