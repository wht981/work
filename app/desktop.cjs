const assert = require("node:assert/strict")
const { spawnSync } = require("node:child_process")
const { mkdtempSync, rmSync } = require("node:fs")
const { tmpdir } = require("node:os")
const { join } = require("node:path")
assert.equal(process.platform, "darwin", "Hidden desktop check requires macOS")
const root = mkdtempSync(
  join(process.env.WORK_TEST_ROOT || tmpdir(), "work-desktop-"),
)
try {
  for (const mode of ["write", "verify", "stale", "held"]) {
    if (mode === "stale") {
      // Only mutate the private fixture while the desktop is fully stopped.
      const update = spawnSync(
        "/usr/bin/sqlite3",
        [
          join(root, "desktop", "work.sqlite"),
          "UPDATE tasks SET current_version='D' WHERE id='WK-42'; SELECT changes();",
        ],
        { encoding: "utf8" },
      )
      assert.equal(update.status, 0, update.stderr)
      assert.equal(update.stdout.trim(), "1")
    }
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
    assert.equal(result.status, 0, mode + " " + (result.error || result.stderr))
    assert.match(result.stdout, /PASS hidden WebView/)
    console.log(mode, result.stdout.trim())
  }
} finally {
  rmSync(root, { recursive: true, force: true })
}
