// Generator for the public API v0.1 namespace. The Rust source of truth is
// contracts/src/api/. This script renders the checked-in schema, TypeScript
// declarations and the API reference. Desktop IPC v1 generation in
// generate.cjs is independent and untouched.
const fs = require("node:fs")
const path = require("node:path")
const { execFileSync } = require("node:child_process")

const PRIMITIVES = {
  String: "string",
  i64: "number",
  f64: "number",
  bool: "boolean",
}

function tsType(type) {
  const optional = type.match(/^Option<(.+)>$/)
  if (optional) return tsType(optional[1]) + " | null"
  const vector = type.match(/^Vec<(.+)>$/)
  if (vector) {
    const inner = tsType(vector[1])
    return (inner.includes(" | ") ? "(" + inner + ")" : inner) + "[]"
  }
  if (Object.hasOwn(PRIMITIVES, type)) return PRIMITIVES[type]
  throw Error("Unsupported wire type " + type)
}

function doc(s) {
  if (!s?.trim()) throw Error("Missing API description")
  return s.replaceAll("|", "\\|").replaceAll("\n", " ")
}

function renderDeclarations(schema) {
  const lines = [
    "// Generated from contracts/src/api/. Do not edit.",
    "declare namespace WorkApiV01 {",
    "  type ApiError = { code: string; reason: string; scope: string | null; allowed: string[] }",
    "  type ApiHello = { client: string; versions: string[]; required: string[]; optional: string[] }",
    "  type Refusal = { capability: string; code: string; reason: string }",
    "  type ApiWelcome = { protocol: string | null; verdict: string; granted: string[]; refused: Refusal[] }",
  ]
  for (const manifest of Object.values(schema.domains)) {
    for (const group of ["objects", "events", "actions"]) {
      for (const [name, entry] of Object.entries(manifest[group])) {
        const body = Object.entries(entry.fields)
          .map(([field, type]) => field + ": " + tsType(type))
          .join("; ")
        lines.push("  type " + name + " = { " + body + " }")
      }
    }
  }
  lines.push("}", "")
  return lines.join("\n")
}

function renderReference(schema) {
  const lines = [
    "# 公共 API v" + schema.version,
    "",
    "由 [Rust 契约](src/api/) 自动生成。修改源定义后运行 `node contracts/api.generate.cjs --write`。请勿手改本文件。",
    "",
    "本命名空间与[桌面 IPC v1](API.md) 相互独立。客户端先发送 ApiHello 协商版本与能力：无共同版本或必需能力未知时拒绝，缺非读取类必需能力时只读降级，可选能力缺失只从授予集排除。只读降级（`read_only`）的 `granted` 只含 `read` 与 `external_read` 能力，写、批准、执行、披露动作无论 granted 列表内容一律拒绝。动作经目录校验后仍由核心按授权判定。错误统一为 ApiError：稳定 code、原因、适用范围和允许动作。可选字段（`Option<…>`）在线端可省略键，省略等价于显式 `null`；TypeScript 声明写作必填可空键以强制调用方作出选择，接收端两种形式等价。",
    "",
    "## 错误码",
    "",
    "| 代码 | 含义 | 允许动作 |",
    "| --- | --- | --- |",
    ...schema.errors.map(
      (e) =>
        "| `" + e.code + "` | " + doc(e.reason) + " | " + e.allowed.map(doc).join("、") + " |",
    ),
    "",
    "## 能力注册表",
    "",
    "| 能力 | 权限 | 含义 |",
    "| --- | --- | --- |",
    ...schema.capabilities.map(
      (c) => "| `" + c.name + "` | `" + c.permission + "` | " + doc(c.description) + " |",
    ),
    "",
    "## 错误映射",
    "",
    doc(schema.errorMapping.policy) + " " + doc(schema.errorMapping.coverage),
    "",
    "core 内部判定名（" +
      schema.errorMapping.outcomeNames.join("、") +
      "）只作内部判定；其中 " +
      schema.errorMapping.resultOnlyOutcomes.join("、") +
      " 是结果类别，永不映射为错误码。v1 线保留桌面专属错误 " +
      schema.errorMapping.v1Only.map((s) => "`" + s + "`").join("、") +
      "，不进入公共错误模型。",
    "",
    "| 代码 | v1 线字符串 | 内部判定 | 候选名（域.名 = 含义） | 说明 |",
    "| --- | --- | --- | --- | --- |",
    ...schema.errorMapping.rows.map(
      (r) =>
        "| `" +
        r.code +
        "` | " +
        (r.v1.length ? r.v1.map((s) => "`" + s + "`").join("、") : "无") +
        " | " +
        (r.outcomes.length ? r.outcomes.join("、") : "无") +
        " | " +
        (r.candidates.length
          ? r.candidates
              .map((c) => doc(c.domain + "." + c.name + " = " + c.meaning))
              .join("；")
          : "无") +
        " | " +
        doc(r.note || "无") +
        " |",
    ),
    "",
    "下列候选名是游标/订阅生命周期或等待类提示，不是错误码：",
    "",
    "| 候选 | 类别 | 含义 |",
    "| --- | --- | --- |",
    ...schema.errorMapping.nonErrorCandidates.map(
      (c) =>
        "| `" + c.domain + "." + c.name + "` | `" + c.kind + "` | " + doc(c.meaning) + " |",
    ),
    "",
    "## 事件信封",
    "",
    doc(schema.eventEnvelope.canonical.rule) +
      " 规范身份字段 `" +
      schema.eventEnvelope.canonical.idField +
      "`，时间戳字段 `" +
      schema.eventEnvelope.canonical.timestampField +
      "`。下列偏差均为适配未决：镜像保留设计稿字段名，不改设计稿。",
    "",
    "| 域 | 事件 | 偏差 | 状态 |",
    "| --- | --- | --- | --- |",
    ...schema.eventEnvelope.deviations.map(
      (d) =>
        "| `" +
        d.domain +
        "` | " +
        d.events.map((e) => "`" + e + "`").join("、") +
        " | " +
        doc(d.issue) +
        " | " +
        doc(d.status) +
        " |",
    ),
    "",
    "## 契约缺口",
    "",
    "| 标识 | 主题 | 详情 | 状态 |",
    "| --- | --- | --- | --- |",
    ...schema.gaps.map(
      (g) =>
        "| `" + g.id + "` | " + doc(g.topic) + " | " + doc(g.detail) + " | `" + g.status + "` |",
    ),
  ]
  for (const [domain, manifest] of Object.entries(schema.domains)) {
    lines.push("", "## 域 " + domain, "")
    for (const [group, title] of [
      ["objects", "对象"],
      ["events", "事件"],
      ["actions", "动作"],
    ]) {
      lines.push("### " + title, "", "| 名称 | 字段 | 说明 |", "| --- | --- | --- |")
      for (const [name, entry] of Object.entries(manifest[group])) {
        const shape = Object.entries(entry.fields)
          .map(([field, type]) => "`" + field + ": " + type + "`")
          .join("、")
        const states = Object.entries(entry.states ?? {})
        const extra =
          (states.length
            ? " 状态：" + states.map(([k, v]) => "`" + k + "` " + doc(v)).join("；") + "。"
            : "") +
          (group === "actions"
            ? " 效果 `" + entry.effect + "`，权限 `" + entry.permission + "`。"
            : "")
        lines.push("| `" + name + "` | " + (shape || "无") + " | " + doc(entry.description) + extra + " |")
      }
    }
  }
  lines.push(
    "",
    "[TypeScript 声明](api.v0.1.d.ts) · [结构清单](api.v0.1.schema.json) · [往返样例](api.sample.v0.1.json) · [ADR 0009](../engineering/decisions/0009-public-api-v01-contract.md)",
    "",
  )
  return lines.join("\n")
}

function render(schema) {
  return {
    "api.v0.1.schema.json": JSON.stringify(schema, null, 2) + "\n",
    "api.v0.1.d.ts": renderDeclarations(schema),
    "API-v0.1.md": renderReference(schema),
  }
}

function apply(directory, files, check) {
  const changed = []
  for (const [file, content] of Object.entries(files)) {
    const target = path.join(directory, file)
    if (fs.existsSync(target) && fs.readFileSync(target, "utf8") === content) continue
    changed.push(file)
    if (!check) {
      const tmp = target + "." + process.pid + ".tmp"
      try {
        fs.writeFileSync(tmp, content, { flag: "wx" })
        fs.renameSync(tmp, target)
      } finally {
        fs.rmSync(tmp, { force: true })
      }
    }
  }
  if (check && changed.length)
    throw Error("Stale " + changed.join(", ") + " — run node contracts/api.generate.cjs --write")
  return changed
}

function source() {
  const raw = execFileSync(
    "sh",
    ["app/cargo.sh", "run", "--quiet", "--locked", "-p", "handoff", "--example", "api_bindings"],
    { encoding: "utf8", stdio: ["ignore", "pipe", "inherit"], cwd: path.join(__dirname, "..") },
  )
  return JSON.parse(raw)
}

function run(check) {
  const changed = apply(__dirname, render(source()), check)
  console.log("API v0.1 " + (changed.length ? "generated " + changed.join(", ") : "up to date"))
}

if (require.main === module) {
  const mode = process.argv[2]
  if (!["--write", "--check"].includes(mode)) throw Error("Unknown mode")
  run(mode === "--check")
}
module.exports = { render, apply, tsType }
