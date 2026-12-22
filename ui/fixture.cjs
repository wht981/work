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
      window.writes = []
      window.calls = []
      window.__TAURI__ = {
        core: {
          invoke: async (cmd, args) => {
            window.calls.push(cmd)
            if (cmd === "read") return structuredClone(state)
            if (cmd === "select_report" && args.expected === state.revision) {
              const item = f.reports
                .slice(0, 2)
                .find((r) => r.event === args.event)
              if (
                !item ||
                (options.currentVersion === "D" && item.event === "design-c")
              )
                throw Error("unknown")
              if (!options.legacy) state.current_version = item.version
              state.report = item
              state.decision = decisions[item.event] ?? null
              state.revision++
              const { report, scene, revision, decision } = state
              return structuredClone({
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
              throw Error("conflict")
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
