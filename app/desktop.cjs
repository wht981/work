const assert = require("node:assert/strict")
const { spawnSync } = require("node:child_process")
const { mkdtempSync, rmSync } = require("node:fs")
const { tmpdir } = require("node:os")
const { join } = require("node:path")
assert.equal(process.platform, "darwin", "Hidden desktop check requires macOS")
const { prepare } = require("../core/tests/desktop.cjs")
for (const stages of [
  ["write", "verify", "stale", "held"],
  ["returns", "switched", "both"],
]) {
  const root = mkdtempSync(
    join(process.env.WORK_TEST_ROOT || tmpdir(), "work-desktop-"),
  )
  try {
    for (const mode of stages) {
      prepare(root, mode)
      const result = spawnSync("target/debug/work-desktop", [], {
        timeout: 30000,
        encoding: "utf8",
        env: {
          ...process.env,
          WORK_QUIET: "1",
          WORK_TEST_ROOT: root,
          WORK_PROBE: mode,
        },
      })
      assert.equal(
        result.status,
        0,
        mode + " " + (result.error || result.stderr),
      )
      assert.match(result.stdout, /PASS hidden WebView/)
      console.log(mode, result.stdout.trim())
    }
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
}
