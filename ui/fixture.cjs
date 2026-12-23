const { pathToFileURL } = require("node:url")
const { resolve } = require("node:path")
const fixture = require("../contracts/sample.json")

// Isolated Tauri substitute. Fail on any command outside the public surface.
exports.load = async (page, options = {}) => {
  await page.route(/^https?:/, (r) => r.abort())
  await page.addInitScript(
    ({ fixture: f, options }) => {
      const state = {
        protocol: options.protocol ?? 1,
        revision: 0,
        scene: f.scene,
        report: f.reports[0],
        current_version: options.currentVersion ?? "C",
        paper: f.paper,
        decision: null,
      }
      if (options.legacy) delete state.current_version
      const decisions = {}
      if (options.held)
        state.decision = decisions["design-c"] = {
          action: "defer",
          event: "design-c",
          target: "WK-42",
          version: "C",
          reason: "",
        }
      // Synthetic server responses only. Production UI receives these values
      // from Rust. Hidden WebView tests exercise the same paths without mocks.
      const projection = () => {
        if (options.legacy) return {}
        const choice = (report) => {
          const { target, event, version } = report
          const current_version =
            event === "design-c" ? (options.currentVersion ?? version) : version
          const stale = version !== current_version
          const decision = stale ? null : (decisions[event] ?? null)
          const pending = !stale && !decision
          return {
            target,
            event,
            version,
            current_version,
            stale,
            decision,
            pending,
            can_defer: pending,
            can_resume: decision?.action === "defer",
            can_return: !stale && decision?.action !== "return",
          }
        }
        const [first, second] = f.reports.slice(0, 2).map(choice)
        const selected = state.report.event === first.event ? first : second
        const pending = first.pending || second.pending
        return {
          review: {
            first,
            second,
            pending,
            queue_pending:
              selected.pending ||
              (selected.decision?.action === "return" && pending),
            all_returned:
              first.decision?.action === "return" &&
              second.decision?.action === "return",
            history:
              options.history && selected === first ? f.reports[2] : null,
          },
        }
      }
      window.writes = []
      window.calls = []
      window.__TAURI__ = {
        core: {
          invoke: async (cmd, args) => {
            window.calls.push(cmd)
            if (cmd === "read" && window.rejectRead) throw Error("unavailable")
            if (cmd === "read")
              return structuredClone({ ...state, ...projection() })
            if (cmd === "select_report" && args.expected === state.revision) {
              const item = f.reports
                .slice(0, 2)
                .find((r) => r.event === args.event)
              if (
                !item ||
                (options.currentVersion === "D" && item.event === "design-c")
              )
                throw "stale selection"
              if (!options.legacy) state.current_version = item.version
              state.report = item
              state.decision = decisions[item.event] ?? null
              state.revision++
              const { report, scene, revision, decision } = state
              return structuredClone({
                ...projection(),
                report,
                scene,
                revision,
                decision,
                ...(!options.legacy && {
                  current_version: state.current_version,
                }),
              })
            }
            const c = args?.change
            if (
              cmd !== "save" ||
              window.rejectWrite ||
              c.expected !== state.revision
            )
              throw "conflict or invalid change"
            if (c.decision) {
              if (
                ["target", "event", "version"].some(
                  (k) => c.decision[k] !== state.report[k],
                )
              )
                throw Error("mismatch")
              decisions[state.report.event] = state.decision =
                c.decision.action === "resume" ? null : c.decision
            }
            state.scene = c.scene
            window.writes.push(c)
            return ++state.revision
          },
        },
      }
    },
    { fixture, options },
  )
  await page.goto(pathToFileURL(resolve("app/dist/index.html")).href)
  await page.waitForSelector("body[data-ready]")
}
