const { copyFileSync, mkdirSync, readdirSync, unlinkSync } = require("node:fs")
const dest = "app/dist"
mkdirSync(dest, { recursive: true })
// Only ship the D13 workspace and the compiled bridge. Drop superseded assets.
const assets = [
  "index.html",
  "workspace.css",
  "director.css",
  "reading.css",
  "examples.js",
  "workspace.js",
  "director.js",
  "brief.js",
  "dock.js",
]
for (const file of readdirSync(dest)) {
  if (file === "style.css") unlinkSync(dest + "/" + file)
  else if (file !== "main.js" && !assets.includes(file))
    throw Error("Unexpected build asset: " + file)
}
for (const file of assets) copyFileSync("ui/" + file, dest + "/" + file)
