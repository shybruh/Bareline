// The mixer's state, and the line to the Rust backend.
import { useEffect, useState } from "react"
import { Channel as Pipe, invoke, isTauri } from "@tauri-apps/api/core"
import { listen } from "@tauri-apps/api/event"
import { receive } from "./live"
import {
  INPUTS,
  OUTPUTS,
  PRESETS,
  SYSTEM,
  initialApps,
  initialChannels,
  type AppEntry,
  type Channel,
  type ChannelId,
  type Device,
} from "./mock"

export type Mixer = {
  channels: Channel[]
  main: { volume: number; muted: boolean; output: string }
  solo: ChannelId | null
  listening: boolean
  apps: { id: string; name: string; channel: ChannelId }[]
  /** Apps that have been sorted once. After that it's up to the user. */
  sorted?: string[]
}

export type VstStatus =
  "loading" | "ready" | "missing" | "instrument" | "refused" | "crashed"
export type FoundVst = { path: string; name: string; format: 2 | 3 }

type World = {
  apps: {
    id: string
    name: string
    live: boolean
    guess?: ChannelId | null
  }[]
  outputs: Device[]
  inputs: Device[]
  mic: "off" | "on" | "old" | "broken"
  /** Channels whose apps are silent to anyone who streams them. */
  replaced: ChannelId[]
  plugins: Partial<Record<string, VstStatus>>
}

const fake: { mixer: Mixer; world: World } = {
  mixer: {
    channels: initialChannels,
    main: { volume: 90, muted: false, output: SYSTEM.id },
    solo: null,
    listening: false,
    apps: initialApps.flatMap((a) =>
      a.channel ? [{ id: a.id, name: a.name, channel: a.channel }] : []
    ),
  },
  world: {
    apps: initialApps,
    outputs: OUTPUTS,
    inputs: INPUTS,
    mic: "off",
    replaced: ["media"],
    plugins: {},
  },
}

/** First run: nothing sounds any different until the user changes something. */
const fresh = (): Mixer => ({
  ...fake.mixer,
  channels: initialChannels.map((c) => ({
    ...c,
    volume: 100,
    ...(c.id !== "mic" && {
      chain: c.chain.filter((p) => p.type === "eq"),
      preset: "Flat",
      bands: PRESETS.Flat(),
    }),
  })),
  main: { volume: 100, muted: false, output: SYSTEM.id },
  apps: [],
})

/** Puts apps we haven't seen before on the channel they most likely belong to.
 * sort.rs does the same, because the window can be closed or asleep. */
function sortApps(m: Mixer, world: World): Mixer {
  const sorted = m.sorted ?? []
  const found = world.apps.filter((a) => a.guess && !sorted.includes(a.id))
  if (!found.length) return m
  return {
    ...m,
    sorted: [...sorted, ...found.map((a) => a.id)],
    apps: [
      ...m.apps,
      ...found
        .filter((a) => !m.apps.some((x) => x.id === a.id))
        .map((a) => ({ id: a.id, name: a.name, channel: a.guess! })),
    ],
  }
}

let start = fake

/** Set by useAudio, and still there while its page is hidden. */
let change: ((f: (m: Mixer) => Mixer) => void) | undefined

/** Call before the first render. */
export async function loadAudio() {
  if (!isTauri()) return
  await listen<boolean>("mic-muted", ({ payload: muted }) =>
    change?.((m) => ({
      ...m,
      channels: m.channels.map((c) => (c.id === "mic" ? { ...c, muted } : c)),
    }))
  )
  const [saved, world] = await invoke<[Mixer | null, World]>("audio_load")
  start = { mixer: sortApps(saved ?? fresh(), world), world }
  const pipe = new Pipe<ArrayBuffer>()
  pipe.onmessage = receive
  await invoke("audio_frames", { to: pipe })
}

/** Puts the mic's effects inside Windows, so every app hears them. */
export async function setMicEffect(on: boolean, device: string) {
  if (!isTauri()) return "done"
  return invoke<"done" | "cancelled" | "refused" | "failed">("mic_effect", {
    on,
    device,
  })
}

let found: Promise<FoundVst[]> | undefined
/** Installed effects. Looks once per start, unless asked to look again. */
export const findVsts = (again = false) =>
  (found =
    (!again && found) ||
    (isTauri()
      ? invoke<FoundVst[]>("vst_scan", { again })
      : Promise.resolve([
          { path: "a", name: "Example EQ", format: 3 },
          { path: "b", name: "Example compressor", format: 2 },
        ])))

/** Called when instruments among new plugins have been left out. */
export const onVsts = (changed: (vsts: FoundVst[]) => void) => {
  if (!isTauri()) return () => {}
  const off = listen<FoundVst[]>("vsts", ({ payload }) => {
    found = Promise.resolve(payload)
    changed(payload)
  })
  return () => void off.then((f) => f())
}

export const openVst = (key: string) => {
  if (isTauri()) void invoke("vst_open", { key })
}
export const retryVst = (key: string) => {
  if (isTauri()) void invoke("vst_retry", { key })
}

export function useAudio(selected: ChannelId) {
  const [mixer, setMixer] = useState(start.mixer)
  const [world, setWorld] = useState(start.world)

  useEffect(() => {
    change = setMixer
  }, [])

  useEffect(() => {
    if (isTauri()) void invoke("audio_set", { state: mixer })
  }, [mixer])

  useEffect(() => {
    if (isTauri()) void invoke("audio_watch", { channel: selected })
  }, [selected])

  useEffect(() => {
    if (!isTauri()) return
    const take = (now: World) => {
      setWorld(now)
      setMixer((m) => sortApps(m, now))
    }
    const off = listen<World>("world", (e) => take(e.payload))
    // Something may have changed between loading and listening.
    void off
      .then(() => invoke<[unknown, World]>("audio_load"))
      .then(([, now]) => take(now))
    return () => void off.then((f) => f())
  }, [])

  const apps: AppEntry[] = [
    ...mixer.apps.map((a) => ({
      ...a,
      live: world.apps.some((w) => w.id === a.id && w.live),
    })),
    ...world.apps
      .filter((w) => !mixer.apps.some((a) => a.id === w.id))
      .map((w) => ({ id: w.id, name: w.name, live: w.live, channel: null })),
  ]

  const moveApp = (id: string, channel: ChannelId | null) =>
    setMixer((m) => {
      const app = apps.find((a) => a.id === id)
      if (!app) return m
      const rest = m.apps.filter((a) => a.id !== id)
      return {
        ...m,
        sorted: [...new Set([...(m.sorted ?? []), id])],
        apps: channel ? [...rest, { id, name: app.name, channel }] : rest,
      }
    })

  return { mixer, setMixer, world, apps, moveApp }
}
