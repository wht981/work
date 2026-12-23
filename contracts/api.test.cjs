const { test } = require("node:test")
const assert = require("node:assert/strict")
const { mkdtempSync, writeFileSync, readFileSync, rmSync } = require("node:fs")
const { tmpdir } = require("node:os")
const { join } = require("node:path")
const { render, apply, tsType } = require("./api.generate.cjs")

function example() {
  return {
    version: "0.1",
    errors: [
      { code: "target_missing", reason: "缺少必需的目标引用。", allowed: ["明确目标后重新提交", "保留输入"] },
    ],
    capabilities: [
      { name: "chat.read", domain: "chat", permission: "read", description: "读取本地已登记事实，无外部副作用。" },
    ],
    errorMapping: {
      policy: "canonical 蛇形码是唯一线上错误码。",
      coverage: "覆盖已评审 README 点名的候选。",
      nonErrorCandidates: [
        { domain: "events", name: "closed", kind: "lifecycle", meaning: "订阅终态。" },
      ],
      outcomeNames: ["Denied", "Unknown"],
      resultOnlyOutcomes: ["Accepted"],
      v1Only: ["hide"],
      rows: [
        {
          code: "target_missing",
          v1: [],
          outcomes: [],
          candidates: [{ domain: "chat", name: "invalid", meaning: "校验失败" }],
          note: "",
        },
      ],
    },
    eventEnvelope: {
      canonical: { idField: "eventId", timestampField: "occurredAt", rule: "事件以标识去重。" },
      deviations: [
        { domain: "chat", events: ["ChatChanged"], issue: "无时间戳字段", status: "适配未决：按 revision 排序" },
      ],
    },
    gaps: [
      { id: "files-request-id", topic: "只读核对缺登记标识", detail: "缺 requestId。", status: "open" },
    ],
    domains: {
      chat: {
        objects: {
          Chat: {
            description: "对话。",
            fields: { id: "String", revision: "i64", title: "String" },
            states: { active: "正常" },
          },
        },
        events: {
          ChatChanged: {
            description: "对话变化。",
            fields: { eventId: "String", chatId: "String", revision: "i64" },
            states: {},
          },
        },
        actions: {
          SaveMessage: {
            description: "保存原话。",
            effect: "write",
            permission: "write",
            fields: { requestId: "String", chatId: "String", referenceIds: "Vec<String>", targetId: "Option<String>", scroll: "f64", pinned: "bool" },
          },
        },
      },
    },
  }
}

test("wire types map to TypeScript and reject unknown types", () => {
  assert.equal(tsType("String"), "string")
  assert.equal(tsType("i64"), "number")
  assert.equal(tsType("f64"), "number")
  assert.equal(tsType("bool"), "boolean")
  assert.equal(tsType("Option<String>"), "string | null")
  assert.equal(tsType("Vec<String>"), "string[]")
  assert.equal(tsType("Option<Vec<i64>>"), "number[] | null")
  assert.equal(tsType("Vec<Option<String>>"), "(string | null)[]")
  assert.throws(() => tsType("HashMap"), /Unsupported wire type/)
  assert.ok(valueMatches("Option<String>", null))
  assert.ok(valueMatches("Option<String>", "x"))
  assert.ok(!valueMatches("i64", 1.5))
  assert.ok(!valueMatches("i64", Number.MAX_SAFE_INTEGER + 1))
  assert.ok(valueMatches("Vec<Option<i64>>", [1, null]))
  assert.ok(!valueMatches("bool", 0))
})

test("render covers types, errors, capabilities and every group", () => {
  const files = render(example())
  assert.deepEqual(Object.keys(files), ["api.v0.1.schema.json", "api.v0.1.d.ts", "API-v0.1.md"])
  const declarations = files["api.v0.1.d.ts"]
  assert.match(declarations, /namespace WorkApiV01/)
  assert.match(declarations, /type Chat = \{ id: string; revision: number; title: string \}/)
  assert.match(declarations, /type ApiError = /)
  assert.match(declarations, /referenceIds: string\[\]/)
  assert.match(declarations, /targetId: string \| null/)
  const reference = files["API-v0.1.md"]
  assert.match(reference, /`target_missing`/)
  assert.match(reference, /`chat\.read`/)
  assert.match(reference, /效果 `write`，权限 `write`/)
  assert.match(reference, /状态：`active` 正常/)
  assert.match(reference, /## 错误映射/)
  assert.match(reference, /chat\.invalid = 校验失败/)
  assert.match(reference, /## 事件信封/)
  assert.match(reference, /## 契约缺口/)
  assert.match(reference, /`files-request-id`/)
  assert.equal(JSON.parse(files["api.v0.1.schema.json"]).domains.chat.objects.Chat.fields.revision, "i64")
})

test("a field change updates schema, declarations and reference together", () => {
  const before = render(example())
  const changed = example()
  changed.domains.chat.objects.Chat.fields.note = "Option<String>"
  const after = render(changed)
  for (const file of Object.keys(after)) {
    assert.notEqual(after[file], before[file])
    assert.match(after[file], /note/)
  }
})

test("check is read-only, write repairs stale outputs and is idempotent", () => {
  const dir = mkdtempSync(join(tmpdir(), "work-api-contract-"))
  try {
    const files = render(example())
    writeFileSync(join(dir, "api.v0.1.d.ts"), "old")
    assert.throws(() => apply(dir, files, true), /Stale .*api\.v0\.1\.d\.ts/)
    assert.equal(readFileSync(join(dir, "api.v0.1.d.ts"), "utf8"), "old")
    assert.deepEqual(new Set(apply(dir, files, false)), new Set(Object.keys(files)))
    assert.deepEqual(apply(dir, files, true), [])
    assert.deepEqual(apply(dir, files, false), [])
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

function valueMatches(type, value) {
  const optional = type.match(/^Option<(.+)>$/)
  if (optional) return value === null || valueMatches(optional[1], value)
  const vector = type.match(/^Vec<(.+)>$/)
  if (vector)
    return Array.isArray(value) && value.every((item) => valueMatches(vector[1], item))
  switch (type) {
    case "String":
      return typeof value === "string"
    case "i64":
      return Number.isSafeInteger(value)
    case "f64":
      return typeof value === "number"
    case "bool":
      return typeof value === "boolean"
    default:
      throw Error("Unsupported wire type " + type)
  }
}

test("checked-in v0.1 samples only use declared types and fields", () => {
  const schema = require("./api.v0.1.schema.json")
  const samples = require("./api.sample.v0.1.json")
  const declared = new Map()
  for (const manifest of Object.values(schema.domains))
    for (const group of ["objects", "events", "actions"])
      for (const [name, entry] of Object.entries(manifest[group]))
        declared.set(name, entry.fields)
  for (const [name, sample] of Object.entries(samples)) {
    const fields = declared.get(name)
    assert.ok(fields, name + " is not declared")
    for (const key of Object.keys(sample)) assert.ok(fields[key], name + "." + key + " is not declared")
    for (const key of Object.keys(fields)) assert.ok(key in sample, name + "." + key + " missing from sample")
    for (const [key, value] of Object.entries(sample))
      assert.ok(
        valueMatches(fields[key], value),
        name + "." + key + " value " + JSON.stringify(value) + " does not match " + fields[key],
      )
  }
})
