// The desktop injects this only into its non-focusable temporary test profile.
window.addEventListener("DOMContentLoaded", async () => {
  const el = (id) => document.getElementById(id)
  const invoke = window.__TAURI__.core.invoke
  const wait = async (check) => {
    for (let i = 0; i < 180; i++) {
      if (check()) return
      await new Promise((r) => setTimeout(r, 30))
    }
    throw Error("timeout")
  }
  const click = (selector) => document.querySelector(selector).click()
  const assert = (value) => {
    if (!value) throw Error("mismatch")
  }
  // Pin the externally observable v1 strings independently of the generator.
  const rejects = async (command, args, code = "invalid") =>
    assert(
      await invoke(command, args).then(
        () => false,
        (actual) => code === null || actual === code,
      ),
    )
  let stage = "read"
  try {
    await wait(() => document.body.dataset.ready === "yes")
    const draft = el("draft"),
      log = el("log")
    const read = () => invoke("read")
    const open = () =>
      click('#stream [data-do="detail"][data-id="manual-enter"]')
    const switchTo = async (index, id) => {
      click('#modal .report[data-id="' + index + '"]')
      await wait(() => el("dialogTitle").textContent.includes(id))
    }
    const linked = () => document.querySelector("#stream .jobrow")
    if (["returns", "switched", "both"].includes(window.checkMode)) {
      const returned = (i) =>
        el("modal")
          .querySelector('.report[data-id="' + i + '"]')
          .textContent.includes("已退回")
      const reject = async (reason) => {
        click('#modal [data-do="reject"]')
        el("comment").value = reason
        click('#modal button[type="submit"]')
        await wait(() => !el("modal").open)
        assert((await read()).decision.reason === reason)
      }
      open()
      if (window.checkMode === "returns") {
        stage = "choose"
        assert((await read()).review.history === null)
        assert(!el("modal").querySelector('[data-do="version"][data-id="B"]'))
        assert(!el("modal").textContent.includes("B 版测试通过"))
        stage = "reject"
        await reject("第一份")
        open()
        assert(returned(0))
        await switchTo(1, "WK-43")
        assert(returned(0) && !returned(1))
        click('#modal [data-do="close"]')
      } else if (window.checkMode === "switched") {
        stage = "restore"
        assert(
          (await read()).report.target === "WK-43" &&
            returned(0) &&
            !returned(1),
        )
        await reject("第二份")
        assert(linked().textContent.includes("已全部退回"))
        const saved = await read()
        assert(
          !saved.review.pending &&
            !saved.review.queue_pending &&
            saved.review.all_returned,
        )
        await rejects(
          "save",
          {
            change: {
              expected: saved.revision,
              scene: saved.scene,
              decision: saved.decision,
            },
          },
          "conflict or invalid change",
        )
        assert((await read()).revision === saved.revision)
      } else {
        stage = "saved"
        assert(returned(0) && returned(1))
        assert(
          !el("modal").querySelector('[data-do="later"],[data-do="reject"]'),
        )
        assert((await read()).review.history === null)
        await switchTo(0, "WK-42")
        assert(returned(0) && returned(1))
        assert(
          !el("modal").querySelector('[data-do="later"],[data-do="reject"]'),
        )
        assert((await read()).decision.reason === "第一份")
        click('#modal [data-do="version"][data-id="B"]')
        const historical = (await read()).review.history
        assert(
          historical.event === "test-b" &&
            el("modal").textContent.includes(historical.evidence),
        )
        assert(
          !el("modal").querySelector('[data-do="later"],[data-do="reject"]'),
        )
        assert(
          !/已退回|已全部退回|已暂缓|第一份|关联会话/.test(
            el("modal").textContent,
          ),
        )
        assert(!el("modal").querySelector(".byline, .report"))
        click('#modal [data-do="version"][data-id="C"]')
        assert(
          returned(0) &&
            returned(1) &&
            el("modal").textContent.includes("第一份"),
        )
        click('#modal [data-do="close"]')
      }
      await invoke("probe", { passed: true, stage })
      await window.finishWork(true)
      return
    }
    if (window.checkMode === "held") {
      stage = "held"
      const state = await read()
      assert(
        state.report.target === "WK-43" && state.decision.action === "defer",
      )
      assert(
        linked().querySelector(".meta").textContent === "WK-43" &&
          linked().textContent.includes("已暂缓"),
      )
      assert(draft.value === "换版后继续写")
      open()
      assert(el("dialogTitle").textContent.includes("WK-43"))
      click('#modal .report[data-id="0"]')
      await wait(() => el("modal").querySelector('[role="alert"]'))
      assert((await read()).report.target === "WK-43")
      click('#modal [data-do="close"]')
      await invoke("probe", { passed: true, stage })
      await window.finishWork(true)
      return
    }
    if (window.checkMode === "write") {
      stage = "reject"
      const current = await read()
      assert(current.protocol === 1 && current.report.event === "design-c")
      await rejects("dispatch", { grant: true }, null)
      await rejects("read", { grant: true })
      await rejects("select_report", {
        expected: current.revision,
        event: "ime-c",
        grant: true,
      })
      await rejects("save", {
        change: {
          expected: current.revision,
          scene: { ...current.scene, note: [0, 0, "none", 0] },
        },
      })
      assert((await read()).revision === current.revision)
      await rejects("save", {
        change: {
          expected: current.revision,
          scene: current.scene,
          grant: true,
        },
      })
      await rejects(
        "select_report",
        {
          expected: current.revision,
          event: "test-b",
        },
        "stale selection",
      )
      await rejects(
        "save",
        { change: { expected: -1, scene: current.scene } },
        "conflict or invalid change",
      )
      stage = "choose"
      el("awake").click()
      click("#arrivals .tinyRow")
      assert(
        el("modal").open &&
          el("modal").textContent.includes(current.report.evidence),
      )
      await switchTo(1, "WK-43")
      click('#modal [data-do="later"]')
      await wait(() => !el("modal").open)
      const held = await read()
      assert(held.report.event === "ime-c" && held.decision.action === "defer")
      stage = "switch"
      open()
      await switchTo(0, "WK-42")
      assert((await read()).decision === null)
      click('#modal [data-do="close"]')
      stage = "paper"
      const node = el("paper").firstChild
      el("paper").focus()
      getSelection().setBaseAndExtent(node, 18, node, 9)
      log.scrollTop = 84
      await window.localBridge.checkpoint()
      open()
      click('#modal [data-do="close"]')
      assert(
        getSelection().anchorOffset === 18 && getSelection().focusOffset === 9,
      )
      stage = "draft"
      draft.focus()
      draft.value = "读到这里，先留半句"
      draft.setSelectionRange(2, 6, "backward")
      draft.dispatchEvent(new Event("input", { bubbles: true }))
      open()
      click('#modal [data-do="reject"]')
      el("comment").value = "请保留候选"
      click('#modal button[type="submit"]')
      await wait(() => !el("modal").open)
    }
    stage = "restore"
    const result = await read()
    stage = "text"
    assert(draft.value === "读到这里，先留半句")
    stage = "range"
    assert(draft.selectionStart === 2 && draft.selectionEnd === 6)
    stage = "direction"
    assert(draft.selectionDirection === "backward")
    stage = "focus"
    assert(document.activeElement === draft)
    stage = "scroll"
    assert(log.scrollTop === 84)
    if (window.checkMode === "stale") {
      stage = "stale"
      assert(
        result.current_version === "D" &&
          result.report.version === "C" &&
          result.decision === null,
      )
      assert(linked().textContent.includes("已过时"))
      open()
      assert(el("modal").textContent.includes("当前为 D 版"))
      assert(!el("modal").querySelector('[data-do="later"],[data-do="reject"]'))
      await rejects(
        "save",
        {
          change: {
            expected: result.revision,
            scene: result.scene,
            decision: {
              target: "WK-42",
              event: "design-c",
              version: "C",
              action: "defer",
              reason: "",
            },
          },
        },
        "conflict or invalid change",
      )
      assert((await read()).revision === result.revision)
      click('#modal [data-do="close"]')
      draft.value = "换版后继续写"
      draft.dispatchEvent(new Event("input", { bubbles: true }))
      await window.localBridge.checkpoint()
      assert((await read()).scene.draft === draft.value)
      open()
      await switchTo(1, "WK-43")
      click('#modal [data-do="close"]')
      await invoke("probe", { passed: true, stage })
      await window.finishWork(true)
      return
    }
    stage = "saved"
    assert(
      result.scene.paper.start === 9 &&
        result.scene.paper.end === 18 &&
        result.scene.paper.direction === "backward" &&
        result.report.event === "design-c" &&
        result.decision.action === "return" &&
        result.decision.reason === "请保留候选",
    )
    open()
    assert(el("modal").textContent.includes("请保留候选"))
    click('#modal [data-do="close"]')
    await invoke("probe", { passed: true, stage })
    await window.finishWork(true)
  } catch {
    await invoke("probe", { passed: false, stage })
  }
})
