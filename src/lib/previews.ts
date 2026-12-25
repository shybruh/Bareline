// Pictures for the clip list. Each is taken once and then kept as an image, so
// no video has to stay open for it.
import { useEffect, useState } from "react"
import type { Clip } from "@/lib/mock"

const WIDTH = 480
/** Videos that may be open at once. */
const WORKERS = 3
const MOST = 12
/** Kills closer together than this look the same. */
const APART = 1.5
const PATIENCE = 10_000

type Pictures = ReadonlyMap<number, string>
type Want = { clip: Clip; times: number[]; hurry: boolean; show: () => void }

const taken = new Map<string, Map<number, string>>()
const wanted = new Map<string, Want>()
const busy = new Set<string>()
const NOTHING: Pictures = new Map()

// A new file can get the name of a deleted one.
const keyOf = (c: Clip) => `${c.id} ${c.length}`

/** The kills, or a few moments spread over the clip. The best one is first. */
export function moments(clip: Clip): number[] {
  const { kills, length } = clip
  if (kills.length) {
    const apart: number[] = []
    for (const k of [...kills].sort((a, b) => a - b))
      if (!apart.length || k - apart[apart.length - 1] > APART) apart.push(k)
    const step = Math.max(1, apart.length / MOST)
    return Array.from({ length: Math.ceil(apart.length / step) }, (_, i) =>
      Math.max(0, apart[Math.floor(i * step)] - 0.2)
    )
  }
  const count = length < 60 ? 4 : 5
  const all = Array.from(
    { length: count },
    (_, i) => ((i + 0.5) / count) * length
  )
  // The start is often a menu or a loading screen.
  return [...all.slice(1), all[0]]
}

const lacks = (key: string, w: Want) =>
  w.times.find((t) => !taken.get(key)?.has(t))

/** Under the mouse first, then clips with no picture at all. */
function next() {
  let best: { key: string; rank: number } | undefined
  for (const [key, w] of wanted) {
    if (busy.has(key) || lacks(key, w) === undefined) continue
    const rank = w.hurry ? 0 : taken.get(key)?.size ? 2 : 1
    if (!best || rank < best.rank) best = { key, rank }
  }
  return best
}

function pump() {
  while (busy.size < WORKERS) {
    const job = next()
    if (!job) return
    busy.add(job.key)
    void film(job.key)
      .catch((e) => {
        // Not again until it scrolls into view once more.
        wanted.delete(job.key)
        console.error("No pictures of a clip", e)
      })
      .finally(() => {
        busy.delete(job.key)
        pump()
      })
  }
}

async function film(key: string) {
  const video = document.createElement("video")
  video.crossOrigin = "anonymous"
  video.muted = true
  video.preload = "auto"
  video.src = wanted.get(key)!.clip.src!
  const canvas = document.createElement("canvas")
  const pen = canvas.getContext("2d")!
  try {
    for (;;) {
      const want = wanted.get(key)
      const t = want && lacks(key, want)
      if (t === undefined) return
      await new Promise((done, fail) => {
        const timer = setTimeout(() => fail(new Error("Too slow")), PATIENCE)
        const end = (then: (v: unknown) => void) => (v: unknown) => {
          clearTimeout(timer)
          then(v)
        }
        video.onseeked = end(done)
        video.onerror = end(() => fail(video.error))
        video.currentTime = t
      })
      canvas.width = WIDTH
      canvas.height = Math.round(
        (WIDTH * video.videoHeight) / (video.videoWidth || 1)
      )
      pen.drawImage(video, 0, 0, canvas.width, canvas.height)
      const url = canvas.toDataURL("image/jpeg", 0.8)
      taken.set(key, (taken.get(key) ?? new Map<number, string>()).set(t, url))
      wanted.get(key)?.show()
      // Others may have nothing to show yet.
      if (!want!.hurry && (next()?.rank ?? 2) < 2) return
    }
  } finally {
    // It would keep loading until it is cleaned up.
    video.removeAttribute("src")
    video.load()
  }
}

/** Pictures by time, as they become ready. */
export function usePreviews(clip: Clip, near: boolean, hurry: boolean) {
  const key = keyOf(clip)
  const [, show] = useState(0)
  useEffect(() => {
    if (!near || !clip.src) return
    const mine = {
      clip,
      times: moments(clip),
      hurry,
      show: () => show((n) => n + 1),
    }
    wanted.set(key, mine)
    pump()
    return () => {
      if (wanted.get(key) === mine) wanted.delete(key)
    }
  }, [clip, key, near, hurry])
  return taken.get(key) ?? NOTHING
}
