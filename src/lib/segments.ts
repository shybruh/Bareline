/** Kept ranges of a clip, in seconds, sorted and never overlapping. */
export type Segment = { id: number; start: number; end: number }

const MIN = 0.3
let nextId = 1
const seg = (start: number, end: number): Segment => ({
  id: nextId++,
  start,
  end,
})

export const whole = (length: number) => [seg(0, length)]

export const total = (s: Segment[]) =>
  s.reduce((n, x) => n + x.end - x.start, 0)

/** One range around every kill; ranges that touch become one. */
export function aroundKills(
  kills: number[],
  length: number,
  before: number,
  after: number
) {
  const out: Segment[] = []
  for (const k of [...kills].sort((a, b) => a - b)) {
    const start = Math.max(0, k - before)
    const end = Math.min(length, k + after)
    const last = out[out.length - 1]
    if (last && start <= last.end) last.end = Math.max(last.end, end)
    else out.push(seg(start, end))
  }
  return out
}

export function split(segments: Segment[], t: number) {
  return segments.flatMap((s) =>
    t > s.start + MIN && t < s.end - MIN
      ? [seg(s.start, t), seg(t, s.end)]
      : [s]
  )
}

/** Drag one edge, stopping at the neighbouring range. */
export function moveEdge(
  segments: Segment[],
  id: number,
  edge: "start" | "end",
  t: number,
  length: number
) {
  const i = segments.findIndex((s) => s.id === id)
  if (i < 0) return segments
  const lo = segments[i - 1]?.end ?? 0
  const hi = segments[i + 1]?.start ?? length
  const s = segments[i]
  const moved =
    edge === "start"
      ? { ...s, start: Math.min(Math.max(t, lo), s.end - MIN) }
      : { ...s, end: Math.max(Math.min(t, hi), s.start + MIN) }
  return segments.map((x) => (x.id === id ? moved : x))
}

/** Where playback should be: skips cut ranges, null once past the end. */
export function playable(segments: Segment[], t: number): number | null {
  for (const s of segments) {
    if (t < s.start) return s.start
    if (t < s.end) return t
  }
  return null
}

/** Bring a cut range back, joining it to whatever it touches. */
export function restore(segments: Segment[], start: number, end: number) {
  const out: Segment[] = []
  for (const s of [...segments, seg(start, end)].sort(
    (a, b) => a.start - b.start
  )) {
    const last = out[out.length - 1]
    const touchesNew = (s.start === start && s.end === end) || last?.end === end
    if (last && touchesNew && s.start - last.end < 0.001) last.end = s.end
    else out.push({ ...s })
  }
  return out
}

/** Position of a clip time once the cuts are closed up, null if it was cut. */
export function toJoined(segments: Segment[], t: number): number | null {
  let at = 0
  for (const s of segments) {
    if (t < s.start) return null
    if (t <= s.end) return at + t - s.start
    at += s.end - s.start
  }
  return null
}

/** The reverse: which clip time sits at a position in the joined timeline. */
export function fromJoined(segments: Segment[], v: number) {
  let at = 0
  for (const s of segments) {
    const d = s.end - s.start
    if (v < at + d) return s.start + Math.max(0, v - at)
    at += d
  }
  return segments[segments.length - 1].end
}
