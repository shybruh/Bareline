import raw from "../../CHANGELOG.md?raw"

export type Release = {
  version: string
  date: string
  intro: string[]
  parts: { title: string; items: string[] }[]
}

function parse(text: string) {
  const releases: Release[] = []
  for (const line of text.split(/\r?\n/)) {
    const release = releases.at(-1)
    const head = line.match(/^## \[(.+?)\](?: - (.+))?/)
    if (head)
      releases.push({
        version: head[1],
        date: head[2] ?? "",
        intro: [],
        parts: [],
      })
    else if (!release) continue
    else if (line.startsWith("### "))
      release.parts.push({ title: line.slice(4), items: [] })
    else if (line.startsWith("- "))
      release.parts.at(-1)?.items.push(line.slice(2))
    else if (line.trim()) release.intro.push(line)
  }
  return releases.filter((r) => r.version !== "Unreleased")
}

/** Newest first, as in the file. */
export const RELEASES = parse(raw)
