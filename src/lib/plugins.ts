import { fmtHz } from "./dsp"

export type PluginType =
  | "denoise"
  | "gate"
  | "eq"
  | "comp"
  | "deess"
  | "level"
  | "limiter"
  | "saturation"
  | "reverb"
  | "pitch"
  | "preamp"

export type Values = Record<string, number>
/** A plugin from someone else. Its own settings are saved under `key`. */
export type Vst = { key: string; path: string; name: string }
export type Plugin = {
  type: PluginType | "vst"
  on: boolean
  values: Values
  vst?: Vst
}
/** Built-in effects are there once per channel, plugins as often as you like. */
export const idOf = (p: Plugin) => p.vst?.key ?? p.type
export const nameOf = (p: Plugin) =>
  p.type === "vst" ? (p.vst?.name ?? "") : PLUGINS[p.type].name
export const MAX_VSTS = 8

export type Param = {
  key: string
  label: string
  min: number
  max: number
  step: number
  initial: number
  log?: boolean
  center?: number
  fmt: (v: number) => string
}

export type PluginDef = {
  name: string
  params: Param[]
  /** Output level in dB for an input level in dB. */
  curve?: (v: Values, x: number) => number
  /** The knob that dragging on the curve moves. */
  handle?: string
}

/** The bottom of a frequency knob switches it off. */
const offAt = (off: number) => (v: number) => (v <= off ? "Off" : fmtHz(v))
const db = (v: number) => `${v.toFixed(0)} dB`
const db1 = (v: number) => `${v.toFixed(1)} dB`
const ms = (v: number) => `${v.toFixed(0)} ms`
const pct = (v: number) => `${v.toFixed(0)}%`
const semi = (v: number) => `${v > 0 ? "+" : ""}${v.toFixed(0)} st`

const p = (
  key: string,
  label: string,
  [min, max, step]: [number, number, number],
  initial: number,
  fmt: (v: number) => string,
  extra: Partial<Param> = {}
): Param => ({ key, label, min, max, step, initial, fmt, ...extra })

const log = { log: true }

function compress(v: Values, x: number) {
  const over = x - v.threshold
  const slope = 1 / v.ratio - 1
  let y = x
  if (v.knee > 0 && Math.abs(over) <= v.knee / 2) {
    y = x + (slope * (over + v.knee / 2) ** 2) / (2 * v.knee)
  } else if (over > 0) {
    y = x + slope * over
  }
  return y + v.makeup
}

function saturate(v: Values, x: number) {
  const dry = Math.pow(10, x / 20)
  const wet = Math.tanh(dry * Math.pow(10, v.drive / 20))
  const mix = v.mix / 100
  return 20 * Math.log10(dry * (1 - mix) + wet * mix)
}

/** The same curve as preamp.rs. Drive bends the top without getting louder. */
function preamp(v: Values, x: number) {
  const bend = 0.025
  const u = Math.pow(10, (x + v.drive) / 20)
  return 20 * Math.log10(Math.asinh(bend * u) / bend) - v.drive + v.gain
}

/** In the order the backend numbers them. */
export const PLUGINS: Record<PluginType, PluginDef> = {
  denoise: {
    name: "Noise suppression",
    params: [p("amount", "Amount", [0, 100, 1], 80, pct)],
  },
  gate: {
    name: "Noise gate",
    handle: "threshold",
    curve: (v, x) => (x >= v.threshold ? x : Math.max(-80, x - v.range)),
    params: [
      p("threshold", "Threshold", [-80, 0, 1], -46, db),
      p("range", "Reduction", [0, 80, 1], 30, db),
      p("attack", "Attack", [1, 50, 1], 2, ms, log),
      p("hold", "Hold", [0, 500, 5], 120, ms),
      p("release", "Release", [10, 1000, 10], 180, ms, log),
    ],
  },
  eq: { name: "EQ", params: [] },
  comp: {
    name: "Compressor",
    handle: "threshold",
    curve: compress,
    params: [
      p("threshold", "Threshold", [-60, 0, 1], -22, db),
      p("ratio", "Ratio", [1, 20, 0.1], 3.5, (v) => `${v.toFixed(1)}:1`, log),
      p("knee", "Knee", [0, 24, 1], 8, db),
      p("attack", "Attack", [1, 100, 1], 8, ms, log),
      p("release", "Release", [10, 1000, 10], 120, ms, log),
      p("makeup", "Makeup", [0, 24, 0.5], 4, db1),
      p("lows", "Skip lows", [20, 300, 5], 20, offAt(20), log),
    ],
  },
  deess: {
    name: "De-esser",
    params: [
      p("freq", "Freq", [2000, 12000, 10], 6500, fmtHz, log),
      p("threshold", "Threshold", [-60, 0, 1], -30, db),
      p("range", "Reduction", [0, 24, 1], 8, db),
    ],
  },
  level: {
    name: "Auto level",
    params: [
      p("target", "Target", [-36, -6, 1], -16, db),
      p("boost", "Max boost", [0, 24, 1], 12, db),
      p("speed", "Speed", [50, 3000, 10], 400, ms, log),
    ],
  },
  limiter: {
    name: "Limiter",
    handle: "ceiling",
    curve: (v, x) => Math.min(x, v.ceiling),
    params: [
      p("ceiling", "Ceiling", [-24, 0, 0.5], -1, db1),
      p("release", "Release", [10, 1000, 10], 80, ms, log),
    ],
  },
  saturation: {
    name: "Saturation",
    curve: saturate,
    params: [
      p("drive", "Drive", [0, 24, 0.5], 6, db1),
      p("tone", "Tone", [-100, 100, 1], 0, pct, { center: 0 }),
      p("mix", "Mix", [0, 100, 1], 50, pct),
    ],
  },
  reverb: {
    name: "Reverb",
    params: [
      p("size", "Size", [0, 100, 1], 40, pct),
      p("decay", "Decay", [0.1, 8, 0.1], 1.2, (v) => `${v.toFixed(1)} s`, log),
      p("mix", "Mix", [0, 100, 1], 20, pct),
    ],
  },
  pitch: {
    name: "Pitch",
    params: [
      p("pitch", "Pitch", [-12, 12, 1], -3, semi, { center: 0 }),
      p("formant", "Formant", [-12, 12, 1], 0, semi, { center: 0 }),
    ],
  },
  preamp: {
    name: "British pre",
    curve: preamp,
    params: [
      p("drive", "Drive", [0, 50, 1], 25, db),
      p("gain", "Gain", [-12, 30, 0.5], 0, db1, { center: 0 }),
    ],
  },
}

export const PLUGIN_TYPES = Object.keys(PLUGINS) as PluginType[]

export const makeVst = (path: string, name: string): Plugin => ({
  type: "vst",
  on: true,
  values: {},
  vst: { key: crypto.randomUUID(), path, name },
})

export const makePlugin = (type: PluginType): Plugin => ({
  type,
  on: true,
  values: Object.fromEntries(
    PLUGINS[type].params.map((x) => [x.key, x.initial])
  ),
})
