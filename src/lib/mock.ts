// Fake data for clips, and for the mixer when it runs in a plain browser.
import type { Band } from "./dsp"
import { makePlugin, type Plugin } from "./plugins"

export type ChannelId = "game" | "chat" | "media" | "mic"

export type Channel = {
  id: ChannelId
  name: string
  volume: number
  muted: boolean
  input?: string
  output: string
  chain: Plugin[]
  preset: string
  bands: Band[]
}

export type AppEntry = {
  id: string
  name: string
  channel: ChannelId | null
  live: boolean
}

export const CHANNEL_IDS: ChannelId[] = ["game", "chat", "media", "mic"]

export const channelColor = (id: ChannelId) => `var(--ch-${id})`

const band = (
  id: number,
  type: Band["type"],
  freq: number,
  gain = 0,
  q = 0.71
): Band => ({ id, type, freq, gain, q, on: true })

const flat = () => [
  band(1, "lowshelf", 90),
  band(2, "peak", 250, 0, 1),
  band(3, "peak", 1000, 0, 1),
  band(4, "peak", 4000, 0, 1),
  band(5, "highshelf", 10000),
]

const shape = (gains: number[]) =>
  flat().map((b, i) => ({ ...b, gain: gains[i] }))

export const PRESETS: Record<string, () => Band[]> = {
  Flat: flat,
  Footsteps: () => [
    band(1, "lowshelf", 110, -5),
    band(2, "peak", 320, -2.5, 1),
    band(3, "peak", 1800, 2, 0.9),
    band(4, "peak", 3600, 5.5, 1.1),
    band(5, "highshelf", 9500, 1.5),
  ],
  "Bass boost": () => shape([6, 1.5, 0, 0, 1]),
  "Clear voice": () => shape([-4, -2, 1.5, 3, 1]),
  Warm: () => shape([2.5, 2, 0, -1.5, -2.5]),
}

export const MIC_PRESETS: Record<string, () => Band[]> = {
  Flat: flat,
  Broadcast: () => [
    band(1, "lowcut", 85),
    band(2, "peak", 240, -3, 1.2),
    band(3, "peak", 900, -1.5, 1),
    band(4, "peak", 4200, 3.5, 0.9),
    band(5, "highshelf", 10500, 2.5),
  ],
  Warm: PRESETS.Warm,
}

export type Device = { id: string; name: string; missing?: boolean }

export const SYSTEM: Device = { id: "default", name: "System default" }
export const MAIN: Device = { id: "main", name: "Main" }
export const NONE: Device = { id: "none", name: "None" }

export const OUTPUTS: Device[] = [
  { id: "headphones", name: "Headphones" },
  { id: "speakers", name: "Speakers" },
  { id: "monitor", name: "Monitor" },
  { id: "headset", name: "Wireless headset", missing: true },
]
export const INPUTS: Device[] = [
  { id: "usb", name: "USB microphone" },
  { id: "webcam", name: "Webcam" },
  { id: "headset", name: "Wireless headset", missing: true },
]

export const initialChannels: Channel[] = [
  {
    id: "game",
    name: "Game",
    volume: 82,
    muted: false,
    output: MAIN.id,
    chain: (["eq"] as const).map(makePlugin),
    preset: "Footsteps",
    bands: PRESETS.Footsteps(),
  },
  {
    id: "chat",
    name: "Chat",
    volume: 68,
    muted: false,
    output: MAIN.id,
    chain: (["denoise", "eq"] as const).map(makePlugin),
    preset: "Clear voice",
    bands: PRESETS["Clear voice"](),
  },
  {
    id: "media",
    name: "Media",
    volume: 41,
    muted: false,
    output: MAIN.id,
    chain: (["eq"] as const).map(makePlugin),
    preset: "Bass boost",
    bands: PRESETS["Bass boost"](),
  },
  {
    id: "mic",
    name: "Mic",
    volume: 75,
    muted: false,
    input: SYSTEM.id,
    output: NONE.id,
    chain: (["denoise", "gate", "eq", "comp", "limiter"] as const).map(
      makePlugin
    ),
    preset: "Broadcast",
    bands: MIC_PRESETS.Broadcast(),
  },
]

export const initialApps: AppEntry[] = [
  { id: "cs2", name: "Counter-Strike 2", channel: "game", live: true },
  { id: "steam", name: "Steam", channel: "game", live: false },
  { id: "discord", name: "Discord", channel: "chat", live: true },
  { id: "spotify", name: "Spotify", channel: "media", live: true },
  { id: "chrome", name: "Chrome", channel: "media", live: false },
]

export type Clip = {
  id: string
  title: string
  game: string
  length: number
  kills: number[]
  day: string
  time: string
  size: number
  hue: number
  /** All sound is in one track, which counts as the game. */
  mixed?: boolean
  favorite?: boolean
  /** Only real clips have these. */
  path?: string
  src?: string
}

export const GAMES = ["Counter-Strike 2", "Valorant", "Apex Legends"]

export const initialClips: Clip[] = [
  {
    id: "a",
    title: "Mirage A hold",
    game: "Counter-Strike 2",
    length: 92,
    kills: [11.4, 38.2, 40.9, 74.6, 77.1],
    day: "Today",
    time: "21:14",
    size: 148,
    hue: 70,
  },
  {
    id: "b",
    title: "Pistol round",
    game: "Counter-Strike 2",
    length: 60,
    kills: [22.5, 26.1, 48.8],
    day: "Today",
    time: "20:51",
    size: 96,
    hue: 45,
  },
  {
    id: "c",
    title: "Ascent retake",
    game: "Valorant",
    length: 60,
    kills: [31.2, 33.7, 36.4, 52.9],
    day: "Today",
    time: "18:30",
    size: 94,
    hue: 200,
  },
  {
    id: "d",
    title: "Last squad",
    game: "Apex Legends",
    length: 120,
    kills: [18.8, 64.1, 69.5, 103.2],
    day: "Yesterday",
    time: "23:42",
    size: 201,
    hue: 20,
  },
  {
    id: "e",
    title: "Inferno banana",
    game: "Counter-Strike 2",
    length: 60,
    kills: [41.6, 44.2],
    day: "Yesterday",
    time: "22:08",
    size: 97,
    hue: 90,
  },
  {
    id: "f",
    title: "Haven C ace",
    game: "Valorant",
    length: 75,
    kills: [12.7, 15.3, 29.8, 58.4, 61.9],
    day: "Yesterday",
    time: "19:17",
    size: 118,
    hue: 160,
  },
]

/** From MB. */
export const fmtSize = (mb: number) =>
  mb < 1000
    ? `${Math.max(1, Math.round(mb))} MB`
    : `${(mb / 1024).toFixed(1)} GB`

export const fmtTime = (s: number, tenths = false) => {
  const h = Math.floor(s / 3600)
  const min = Math.floor(s / 60) - h * 60
  const r = s - h * 3600 - min * 60
  const m = h ? `${h}:${String(min).padStart(2, "0")}` : min
  return tenths
    ? `${m}:${(Math.floor(r * 10) / 10).toFixed(1).padStart(4, "0")}`
    : `${m}:${String(Math.floor(r)).padStart(2, "0")}`
}
