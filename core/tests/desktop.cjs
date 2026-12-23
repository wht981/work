// Mutate only the E2E runner's fresh fixture between hidden desktop processes.
const assert = require("node:assert/strict")
const { spawnSync } = require("node:child_process")
const { join } = require("node:path")
const historical = require("../../contracts/sample.json").reports[2]
exports.prepare = (root, mode) => {
  const quote = (value) => "'" + value.replaceAll("'", "''") + "'"
  const b = historical
  const values = [
    b.source,
    b.account,
    b.event,
    b.target,
    b.version,
    JSON.stringify(b),
  ].map(quote)
  const sql = {
    stale:
      "UPDATE tasks SET current_version='D' WHERE id='WK-42'; SELECT changes();",
    switched: "SELECT count(*) FROM reports WHERE version='B';",
    both:
      "INSERT INTO reports VALUES(" + values.join(",") + "); SELECT changes();",
  }[mode]
  if (!sql) return
  const update = spawnSync(
    "/usr/bin/sqlite3",
    [join(root, "desktop", "work.sqlite"), sql],
    { encoding: "utf8" },
  )
  assert.equal(update.status, 0, update.stderr)
  assert.equal(update.stdout.trim(), mode === "switched" ? "0" : "1")
}
