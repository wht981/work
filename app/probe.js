// Injected only into an isolated, non-focusable WKWebView.
window.addEventListener("DOMContentLoaded", async () => {
  const el = (id) => document.getElementById(id)
  const wait = async (check) => {
    for (let n = 0; n < 180; n++) {
      if (check()) return
      await new Promise((resolve) => setTimeout(resolve, 30))
    }
    throw Error("timeout")
  }
  const invoke = window.__TAURI__.core.invoke
  try {
    await wait(() => document.body.dataset.ready)
    const draft = el("draft"),
      paper = el("paper")
    if (window.checkMode === "write") {
      for (const event of ["ime-c", "design-c"]) {
        el("director").click()
        el("pick").value = event
        el("pick").dispatchEvent(new Event("change"))
        await wait(() => !document.querySelector("dialog").open)
        if (!(await invoke("read")).report.event.includes(event))
          throw Error("selection")
        if (event === "ime-c") {
          el("director").click()
          el("defer").click()
          await wait(() => el("hint").textContent.includes("已暂缓"))
        }
      }
      if (el("last").textContent) throw Error("decision leak")
      const current = await invoke("read")
      if (
        await invoke("dispatch", { grant: true }).then(
          () => true,
          () => false,
        )
      )
        throw Error("execution exposed")
      const forged = {
        expected: current.revision,
        scene: current.scene,
        grant: true,
      }
      if (
        await invoke("save", { change: forged }).then(
          () => true,
          () => false,
        )
      )
        throw Error("forged")
      paper.setSelectionRange(9, 18, "backward")
      paper.scrollTop = 84
      draft.focus()
      draft.value = "读到这里，先留半句"
      draft.setSelectionRange(2, 6, "backward")
      draft.dispatchEvent(new Event("input"))
      el("director").click()
      if (
        !el("source").textContent.includes("C 版") ||
        !el("evidence").textContent.includes("方案二")
      )
        throw Error("evidence")
      el("reason").value = "请保留候选"
      el("return").click()
      await wait(() => el("hint").textContent.includes("已退回"))
    }
    const ok =
      draft.value === "读到这里，先留半句" &&
      draft.selectionStart === 2 &&
      draft.selectionEnd === 6 &&
      draft.selectionDirection === "backward" &&
      paper.selectionStart === 9 &&
      paper.selectionEnd === 18 &&
      paper.selectionDirection === "backward" &&
      document.activeElement === draft &&
      paper.scrollTop === 84 &&
      el("last").textContent.includes("请保留候选")
    await invoke("probe", { passed: ok })
    if (ok) await window.finishWork(true)
  } catch {
    await invoke("probe", { passed: false })
  }
})
