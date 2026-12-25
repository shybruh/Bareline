import { useEffect, useRef } from "react"
import { isTauri } from "@tauri-apps/api/core"
import { CHANNEL_IDS, type ChannelId } from "./mock"
import { PLUGIN_TYPES, type PluginType } from "./plugins"

type Draw = (t: number, dt: number) => void

const real = isTauri()
const drawing = new Set<Draw>()
let raf = 0
let last = 0
/** Draws everything once. In the app that is once per frame of sound, so
 * nothing runs while the backend is quiet; a browser just keeps going. */
const draw = (now: number) => {
  const dt = Math.min(0.1, (now - last) / 1000)
  last = now
  raf = real ? 0 : requestAnimationFrame(draw)
  for (const cb of drawing) cb(now / 1000, dt)
}
const drawSoon = () => {
  if (!raf && drawing.size) raf = requestAnimationFrame(draw)
}

/** For meters and graphs, which shouldn't re-render React. */
export function useFrame(cb: Draw) {
  const ref = useRef(cb)
  useEffect(() => {
    ref.current = cb
  })
  useEffect(() => {
    const mine: Draw = (t, dt) => ref.current(t, dt)
    drawing.add(mine)
    drawSoon()
    return () => {
      drawing.delete(mine)
      if (drawing.size) return
      cancelAnimationFrame(raf)
      raf = 0
    }
  }, [])
}

/** Runs every animation frame while `on`, with the seconds since the last. */
export function useClock(on: boolean, cb: (dt: number) => void) {
  const ref = useRef(cb)
  useEffect(() => {
    ref.current = cb
  })
  useEffect(() => {
    if (!on) return
    let last = performance.now()
    const tick = (now: number) => {
      ref.current(Math.min(0.1, Math.max(0, now - last) / 1000))
      last = now
      id = requestAnimationFrame(tick)
    }
    let id = requestAnimationFrame(tick)
    return () => cancelAnimationFrame(id)
  }, [on])
}

const wobble = (t: number, s: number) =>
  (Math.sin(t * 7.3 + s) +
    Math.sin(t * 12.7 + s * 2.1) +
    Math.sin(t * 3.1 + s * 0.7)) /
    6 +
  0.5

/** Fake input level, 0 to 1. */
function fakeLevel(id: ChannelId, t: number) {
  switch (id) {
    case "game":
      return (
        0.45 + 0.3 * wobble(t, 1) + (t % 5 < 0.5 ? 0.2 * (1 - (t % 5) * 2) : 0)
      )
    case "chat":
      return Math.sin(t * 0.6) > 0 ? 0.35 + 0.45 * wobble(t * 1.4, 4) : 0.03
    case "media":
      return 0.5 + 0.35 * Math.pow(1 - ((t * 2) % 1), 2) * wobble(t, 9) + 0.1
    case "mic":
      return Math.sin(t * 0.8 + 2) > -0.2
        ? 0.4 + 0.4 * wobble(t * 1.2, 7)
        : 0.08
  }
}

/** Fake spectrum, 0 to 1, for x across the graph. */
const fakeSpectrum = (id: ChannelId, x: number, t: number) => {
  const tilt =
    id === "mic" || id === "chat"
      ? Math.exp(-((x - 0.42) ** 2) / 0.05)
      : 1 - x * 0.75
  const detail =
    0.55 + 0.25 * Math.sin(x * 34 + t * 5) + 0.2 * Math.sin(x * 71 - t * 8)
  return Math.max(0, tilt * detail * fakeLevel(id, t))
}

// One frame from the backend. The layout matches monitor.rs, and effects are
// in the same order as PLUGINS.
const POINTS = 96
const FX_IN = (CHANNEL_IDS.length + 1) * 2
const FX_GAIN = FX_IN + PLUGIN_TYPES.length
const SPECTRA = FX_GAIN + PLUGIN_TYPES.length
const SCOPES = { noisy: 0, clean: 1, eq: 2 }
let frame = new Float32Array(SPECTRA + 3 * POINTS)
export const receive = (data: ArrayBuffer) => {
  frame = new Float32Array(data)
  drawSoon()
}

const toDb = (v: number) => 20 * Math.log10(Math.max(v, 1e-6))
const meter = (v: number) => Math.min(1, Math.max(0, 1 + toDb(v) / 60))

/** Meter height after the fader, 0 to 1. `fake` is used in a plain browser. */
export const meterLevel = (
  at: ChannelId | "main",
  side: number,
  fake: () => number
) => {
  if (!real) return fake()
  const i = at === "main" ? CHANNEL_IDS.length : CHANNEL_IDS.indexOf(at)
  return meter(frame[i * 2 + side])
}

export const fakeMeter = fakeLevel

/** Level going into an effect, in dB. */
export const effectInput = (type: PluginType, id: ChannelId, t: number) =>
  real
    ? toDb(frame[FX_IN + PLUGIN_TYPES.indexOf(type)])
    : -62 + fakeLevel(id, t) * 62

/** How much an effect turns the sound up or down, in dB, or null in a browser. */
export const effectGain = (type: PluginType) =>
  real ? frame[FX_GAIN + PLUGIN_TYPES.indexOf(type)] : null

/** Spectrum height, 0 to 1, for x across the graph. */
export function spectrum(
  scope: keyof typeof SCOPES,
  id: ChannelId,
  x: number,
  t: number
) {
  if (!real) return fakeSpectrum(id, x, t)
  const at = x * (POINTS - 1)
  const i = Math.min(POINTS - 2, Math.floor(at))
  const o = SPECTRA + SCOPES[scope] * POINTS + i
  return frame[o] + (frame[o + 1] - frame[o]) * (at - i)
}
