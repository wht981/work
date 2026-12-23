const { test } = require("node:test")
const assert = require("node:assert/strict")
const { mkdtempSync, writeFileSync, readFileSync, rmSync } = require("node:fs")
const { tmpdir } = require("node:os")
const { join } = require("node:path")
const { baselines, incompatible } = require("./compat.cjs")
const { apply, render } = require("./generate.cjs")
const old = require("./compat/v1.json")
test("archived v1 guards both common rejection codes on every original command", () => {
  const [, archived] = baselines()[0]
  const current = require("./desktop.schema.json")
  assert.deepEqual(incompatible(archived, current), [])
  for (const name of Object.keys(old.commands)) {
    for (const code of ["sender", "invalid"]) {
      const next = structuredClone(current)
      const command = next.commands[name]
      command.errors = command.errors.filter((value) => value !== code)
      assert.deepEqual(incompatible(archived, next), [
        name + " removed error " + code,
      ])
    }
  }
})
function errors(change) {
  const next = structuredClone(old)
  change(next)
  return incompatible(old, next)
}
test("existing callers tolerate a new operation, optional input and extra response field", () => {
  assert.deepEqual(
    errors((s) => {
      s.commands.lookup = s.commands.read
      s.types.Change.hint = "Option<String>"
      s.types.Report.new_value = "bool"
    }),
    [],
  )
})
for (const [reason, change, message] of [
  ["removed command", (s) => delete s.commands.save, /missing command save/],
  [
    "changed request envelope",
    (s) => (s.commands.save.input = "Change"),
    /save.request/,
  ],
  [
    "changed result",
    (s) => (s.commands.read.output = "Snapshot"),
    /read.response/,
  ],
  [
    "missing output field",
    (s) => delete s.types.Report.evidence,
    /report.evidence/,
  ],
  [
    "nested required input",
    (s) => (s.types.Anchor.offset = "u32"),
    /added required input/,
  ],
  [
    "optional to required",
    (s) => (s.types.Change.decision = "Decision"),
    /decision changed/,
  ],
  [
    "removed input",
    (s) => delete s.types.Selection.event,
    /select_report.request.event/,
  ],
  [
    "changed number range",
    (s) => (s.types.Anchor.start = "i64"),
    /changed from u32 to i64/,
  ],
  ["removed error", (s) => (s.commands.finish.errors = []), /removed error/],
  ["version change", (s) => s.protocol++, /protocol version/],
])
  test(reason, () => assert.match(errors(change).join("\n"), message))

test("a field change updates type, documentation and compatibility manifest together", () => {
  const example = {
    protocol: 1,
    commands: {
      example: {
        input: "NoArgs",
        output: "Example",
        errors: [],
        description: "读取示例。",
      },
    },
    types: {
      NoArgs: { fields: {}, description: "无参数。" },
      Example: { fields: { name: "String" }, description: "样例。" },
    },
  }
  const original = render(example)
  example.types.Example.fields.label = "String"
  const updated = render(example)
  for (const [file, contents] of Object.entries(updated)) {
    assert.notEqual(contents, original[file])
    assert.match(contents, /label/)
  }
  example.types.Example.fields.label = "unmapped"
  assert.throws(() => render(example), /Unsupported/)
})
test("check is read-only, generation repairs missing and stale outputs and is idempotent", () => {
  const dir = mkdtempSync(join(tmpdir(), "work-contract-"))
  try {
    const outputs = {
      "desktop.d.ts": "new",
      "API.md": "docs",
      "desktop.schema.json": "{}",
    }
    const file = join(dir, "API.md")
    writeFileSync(file, "old")
    assert.throws(() => apply(dir, outputs, true), /Stale .*API.md/)
    assert.equal(readFileSync(file, "utf8"), "old")
    assert.deepEqual(apply(dir, outputs, false), Object.keys(outputs))
    assert.deepEqual(apply(dir, outputs, true), [])
    assert.deepEqual(apply(dir, outputs, false), [])
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test("common and per-command errors flow into declarations, reference and manifest", () => {
  const schema = {
    protocol: 1,
    types: { NoArgs: { fields: {}, description: "无参数。" } },
    commands: {
      example: {
        input: "NoArgs",
        output: "()",
        description: "示例。",
        errors: ["rejected sender", "test refusal"],
      },
    },
  }
  for (const content of Object.values(render(schema))) {
    assert.match(content, /rejected sender/)
    assert.match(content, /test refusal/)
    assert.doesNotMatch(content, /`sender`|`invalid`/)
  }
})
