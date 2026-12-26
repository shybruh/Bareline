import { useState } from "react"
import { invoke, isTauri } from "@tauri-apps/api/core"
import { toast } from "sonner"

export type Prefs = {
  theme: "Dark" | "Light"
  layout: "Compact" | "Standard"
  /** Also the one Bareline opens on. */
  firstTab: "Audio" | "Clips"
  closeToTray: boolean
  replay: boolean
  clipSeconds: number
  /** Lines, or 0 for the same as the game. */
  height: number
  fps: number
  codec: "h264" | "hevc"
  quality: "standard" | "high" | "highest" | "custom"
  /** Mbps, for custom. */
  bitrate: number
  /** Say when a game is being recorded, and what was saved at the end. */
  card: boolean
  /** Empty for the usual place. */
  folder: string
  clipKey: string
  recordKey: string
  micKey: string
  /** Look for kills in Counter-Strike 2. */
  cs2: boolean
  /** Look for kills in the picture of Overwatch. */
  overwatch: boolean
  valorant: boolean
  league: boolean
  rocketLeague: boolean
  /** Kills in a row that save a clip, or 0 to only mark them. */
  killClips: number
}

let start: Prefs = {
  theme: "Dark",
  layout: "Compact",
  firstTab: "Audio",
  closeToTray: true,
  replay: true,
  clipSeconds: 60,
  height: 0,
  fps: 60,
  codec: "h264",
  quality: "standard",
  bitrate: 50,
  card: true,
  folder: "",
  clipKey: "Alt+F10",
  recordKey: "Alt+F9",
  micKey: "Alt+M",
  cs2: false,
  overwatch: true,
  valorant: true,
  league: true,
  rocketLeague: false,
  killClips: 3,
}

/** Call before the first render. */
export async function loadPrefs() {
  if (isTauri()) start = await invoke<Prefs>("prefs_load")
}

const TIMES = { standard: 1, high: 1.75, highest: 3 }

/** Mbps, the way replay.rs works it out. A game is taken to fill the screen. */
export function mbps(p: Prefs) {
  if (p.quality === "custom") return p.bitrate
  const lines = Math.round(screen.height * devicePixelRatio)
  const h = Math.min(p.height || lines, lines)
  const w = (h * screen.width) / screen.height
  const bits = w * h * p.fps * (p.codec === "hevc" ? 0.11 : 0.16)
  const good = Math.min(Math.max(bits, 4e6), 80e6)
  return Math.min((good * TIMES[p.quality]) / 1e6, 200)
}

export function usePrefs() {
  const [prefs, set] = useState(start)
  const change = (p: Partial<Prefs>) => {
    const next = { ...prefs, ...p }
    set(next)
    if (isTauri())
      invoke("prefs_save", { prefs: next }).catch((e) => toast.error(String(e)))
  }
  return [prefs, change] as const
}
