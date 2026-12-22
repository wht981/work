// Compatibility direction: an existing renderer must still work with the new host.
const { execFileSync, spawnSync } = require("node:child_process")
const { readFileSync } = require("node:fs")

function signature(schema) {
  const map = (items, f) =>
    Object.fromEntries(Object.entries(items).map(([k, v]) => [k, f(v)]))
  return {
    protocol: schema.protocol,
    commands: map(schema.commands, ({ input, output, errors }) => ({
      input,
      output,
      errors,
    })),
    types: map(schema.types, ({ fields }) => fields),
  }
}
const optional = (type) => /^Option<[^<>]+>$/.test(type)
const inner = (type) => (optional(type) ? type.slice(7, -1) : type)

function incompatible(old, next) {
  const failures = []
  if (next.protocol !== old.protocol) failures.push("protocol version changed")
  const checked = new Set()
  function compare(before, after, path, input) {
    if (before !== after) {
      failures.push(
        path + " changed from " + before + " to " + (after ?? "missing"),
      )
      return
    }
    const name = inner(before)
    const key = (input ? "request:" : "response:") + name
    if (!Object.hasOwn(old.types, name) || checked.has(key)) return
    checked.add(key)
    const fields = next.types[name]
    if (!fields) {
      failures.push("missing type " + name)
      return
    }
    const prior = old.types[name]
    for (const [field, type] of Object.entries(prior))
      compare(type, fields[field], path + "." + field, input)
    if (input)
      for (const [field, type] of Object.entries(fields))
        if (!Object.hasOwn(prior, field) && !optional(type))
          failures.push(path + "." + field + " added required input")
  }
  for (const [name, cmd] of Object.entries(old.commands)) {
    const current = next.commands[name]
    if (!current) {
      failures.push("missing command " + name)
      continue
    }
    compare(cmd.input, current.input, name + ".request", true)
    compare(cmd.output, current.output, name + ".response", false)
    for (const error of cmd.errors)
      if (!current.errors.includes(error))
        failures.push(name + " removed error " + error)
  }
  return failures
}

// Keep the first v1 shape even in source archives. In a Git checkout also check
// the previous public shape, so later additive changes gain protection on merge.
function baselines() {
  const v1 = JSON.parse(readFileSync(__dirname + "/compat/v1.json", "utf8"))
  // The original v1 manifest omitted the two rejections documented globally.
  // Pin those historical wire values independently of today's Rust definitions.
  for (const command of Object.values(v1.commands))
    command.errors.push("sender", "invalid")
  const list = [["v1", v1]]
  const git = (...args) =>
    execFileSync("git", args, { encoding: "utf8" }).trim()
  const exists = (ref) =>
    spawnSync("git", ["rev-parse", "--verify", "--quiet", ref], {
      stdio: "ignore",
    }).status === 0
  const pr = process.env.GITHUB_EVENT_NAME === "pull_request"
  let ref
  if (pr && process.env.GITHUB_EVENT_PATH) {
    ref = JSON.parse(readFileSync(process.env.GITHUB_EVENT_PATH, "utf8"))
      .pull_request.base.sha
    if (!/^[0-9a-f]{40}$/.test(ref)) throw Error("Invalid PR base")
  } else if (exists("refs/remotes/origin/main")) {
    ref = git("merge-base", "HEAD", "refs/remotes/origin/main")
  }
  const path = "contracts/desktop.schema.json"
  if (ref && git("ls-tree", "--name-only", ref, "--", path))
    list.push([ref, JSON.parse(git("show", ref + ":" + path))])
  return list
}
module.exports = { signature, optional, inner, incompatible, baselines }
