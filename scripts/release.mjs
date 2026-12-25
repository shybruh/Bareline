// Gets the files of a release ready, after `tauri build`:
//   node scripts/release.mjs v0.1.0
// Leaves the installer, the portable app, latest.json and notes.md in release/.
import { execFileSync } from "node:child_process"
import { copyFileSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs"

const REPO = "https://github.com/shybruh/bareline"
const BUILT = "src-tauri/target/release"
const SETUP = "Bareline-setup.exe"
const PORTABLE = "Bareline-portable.exe"

const { version } = JSON.parse(readFileSync("package.json", "utf8"))
const tag = process.argv[2]
if (tag !== `v${version}`) throw new Error(`The tag is ${tag}, but package.json says ${version}`)

const section = readFileSync("CHANGELOG.md", "utf8")
  .split(/^(?=## )/m)
  .find((s) => s.startsWith(`## [${version}]`))
if (!section) throw new Error(`CHANGELOG.md has nothing about ${version}`)
const notes = section.replace(/^.*\r?\n/, "").trim()

rmSync("release", { recursive: true, force: true })
mkdirSync("release")
writeFileSync("release/notes.md", notes + "\n")

copyFileSync(`${BUILT}/bundle/nsis/Bareline_${version}_x64-setup.exe`, `release/${SETUP}`)
copyFileSync(`${BUILT}/bareline.exe`, `release/${PORTABLE}`)

const platform = (file) => {
  const args = ["node_modules/@tauri-apps/cli/tauri.js", "signer", "sign", "--app-version", version, `release/${file}`]
  execFileSync(process.execPath, args, { stdio: ["ignore", "ignore", "inherit"] })
  const signature = readFileSync(`release/${file}.sig`, "utf8").trim()
  rmSync(`release/${file}.sig`)
  return { url: `${REPO}/releases/download/${tag}/${file}`, signature }
}
const latest = {
  version,
  notes,
  pub_date: new Date().toISOString(),
  platforms: {
    "windows-x86_64": platform(SETUP),
    "windows-x86_64-portable": platform(PORTABLE),
  },
}
writeFileSync("release/latest.json", JSON.stringify(latest, null, 2) + "\n")
