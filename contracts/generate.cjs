const fs = require("node:fs")
const path = require("node:path")
const { execFileSync } = require("node:child_process")
const {
  signature,
  optional,
  inner,
  incompatible,
  baselines,
} = require("./compat.cjs")

function render(schema) {
  const wire = signature(schema)
  const primitives = {
    String: "string",
    bool: "boolean",
    i64: "number",
    u32: "number",
    Protocol: String(schema.protocol),
    "()": "void",
  }
  const ts = (type) => {
    if (optional(type)) return ts(inner(type)) + " | null"
    if (Object.hasOwn(primitives, type)) return primitives[type]
    if (!Object.hasOwn(schema.types, type))
      throw Error("Unsupported wire type " + type)
    return type
  }
  const doc = (s) => {
    if (!s?.trim()) throw Error("Missing API description")
    return s.replaceAll("|", "\\|").replaceAll("\n", " ")
  }
  // Serde accepts omitted Option fields on input, but serializes None as null.
  const inputs = new Set()
  function requestType(type) {
    const name = inner(type)
    if (inputs.has(name) || !Object.hasOwn(wire.types, name)) return
    inputs.add(name)
    for (const field of Object.values(wire.types[name])) requestType(field)
  }
  for (const cmd of Object.values(wire.commands)) requestType(cmd.input)
  const types = [],
    fields = [],
    commands = [],
    rows = []
  for (const [name, record] of Object.entries(schema.types)) {
    const attrs = Object.entries(record.fields)
    const body = attrs
      .map(
        ([field, type]) =>
          field +
          (inputs.has(name) && optional(type) ? "?" : "") +
          ": " +
          ts(type),
      )
      .join("; ")
    if (name !== "NoArgs") types.push("  type " + name + " = { " + body + " }")
    else if (attrs.length) throw Error("NoArgs must remain empty")
    const shape = attrs
      .map(([field, type]) => "`" + field + ": " + type + "`")
      .join("、")
    fields.push(
      "| `" +
        name +
        "` | " +
        (shape || "无") +
        " | " +
        doc(record.description) +
        " |",
    )
  }
  for (const [name, c] of Object.entries(schema.commands)) {
    const args = c.input === "NoArgs" ? "undefined" : ts(c.input)
    commands.push("    " + name + ": [" + args + ", " + ts(c.output) + "]")
    rows.push(
      "| `" +
        name +
        "` | `" +
        args +
        "` | `" +
        ts(c.output) +
        "` | " +
        doc(c.description) +
        " | " +
        c.errors.map((e) => "`" + doc(e) + "`").join("、") +
        " |",
    )
  }
  const declarations = [
    "// Generated from contracts/src/desktop.rs. Do not edit.",
    "declare namespace WorkIPC {",
    ...types,
    "  interface DesktopErrors {",
    ...Object.entries(schema.commands).map(
      ([name, c]) =>
        "    " +
        name +
        ": " +
        (c.errors.map((code) => JSON.stringify(code)).join(" | ") || "never"),
    ),
    "  }",
    "  interface DesktopCommands {",
    ...commands,
    "  }",
    "}",
    "",
  ].join("\n")
  const api = [
    "# 桌面交接 IPC v" + schema.protocol,
    "",
    "由 [Rust 契约](src/desktop.rs) 自动生成。修改源定义后运行 `npm run web`。请勿手改本文件。",
    "",
    "只有内置主页面可以调用。参数列是交给 Tauri invoke 的整个对象，返回列是 Promise 的成功值。错误列列出该命令可返回的业务错误码，传输异常另行处理。隐藏测试探针不属于产品协议。",
    "",
    "## 命令",
    "",
    "| 命令 | 参数 | 返回 | 行为 | 错误码 |",
    "| --- | --- | --- | --- | --- |",
    ...rows,
    "",
    "## 数据结构",
    "",
    "Option 表示可为 null，作为输入字段时还可省略。Protocol 固定为 " +
      schema.protocol +
      "。数值须符合对应整数范围，修订号受 JavaScript 安全整数范围约束。",
    "",
    "| 类型 | 字段 | 含义与约束 |",
    "| --- | --- | --- |",
    ...fields,
    "",
    "[TypeScript 声明](desktop.d.ts) · [调用示例与失败恢复](GUIDE.md) · [开发职责](../engineering/decisions/README.md)",
    "",
  ].join("\n")
  return {
    "desktop.d.ts": declarations,
    "API.md": api,
    "desktop.schema.json": JSON.stringify(wire, null, 2) + "\n",
  }
}

function apply(directory, files, check) {
  const changed = []
  for (const [file, content] of Object.entries(files)) {
    const target = path.join(directory, file)
    if (fs.existsSync(target) && fs.readFileSync(target, "utf8") === content)
      continue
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
    throw Error(
      "Stale " + changed.join(", ") + " — run npm run contract:generate",
    )
  return changed
}

function run(check) {
  const raw = execFileSync(
    "sh",
    [
      "app/cargo.sh",
      "run",
      "--quiet",
      "--locked",
      "-p",
      "handoff",
      "--example",
      "bindings",
    ],
    { encoding: "utf8", stdio: ["ignore", "pipe", "inherit"] },
  )
  const schema = JSON.parse(raw)
  const files = render(schema),
    bases = baselines()
  for (const [ref, prior] of bases) {
    const errors = incompatible(prior, signature(schema))
    if (errors.length)
      throw Error("Incompatible with " + ref + "\n" + errors.join("\n"))
  }
  const changed = apply(__dirname, files, check)
  console.log(
    "IPC compatible with " +
      bases.map(([ref]) => ref).join(", ") +
      (changed.length ? " · generated " + changed.join(", ") : " · up to date"),
  )
}
if (require.main === module) {
  const mode = process.argv[2]
  if (!["--watch", "--write", "--check", "--build"].includes(mode))
    throw Error("Unknown mode")
  const ci = !!process.env.CI && process.env.CI !== "false"
  if (mode === "--watch") {
    if (ci) throw Error("Watch mode is local only")
    let timer
    function refresh() {
      try {
        run(false)
      } catch (e) {
        console.error(e.message)
      }
    }
    fs.watch(path.join(__dirname, "src"), (_, file) => {
      if (file && !file.endsWith(".rs")) return
      clearTimeout(timer)
      timer = setTimeout(refresh, 150)
    })
    refresh()
  } else run(mode === "--check" || (ci && mode === "--build"))
}
module.exports = { render, apply }
