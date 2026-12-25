import { useCallback, useEffect, useRef, useState, type RefObject } from "react"
import { invoke } from "@tauri-apps/api/core"
import { clamp } from "@/lib/dsp"
import { CHANNEL_IDS, type ChannelId, type Clip } from "@/lib/mock"

/** Track names inside the file, see sound.rs. */
const TRACK: Record<ChannelId, string> = {
  game: "Game",
  chat: "Chat",
  media: "Media",
  mic: "Mic",
}

/** Peaks per second, for the waveforms. */
export const PEAKS = 100
export type Peaks = Partial<Record<ChannelId, Float32Array>>
type Sound = { buffer: AudioBuffer; skip: number }

const RATE = 48_000
/** Seconds of sound that are loaded at a time. */
const CHUNK = 30
/** How many of those each track keeps, because they take about 11 MB. */
const KEEP = 4

function peaksOf({ buffer, skip }: Sound) {
  const step = RATE / PEAKS
  const from = Math.round(skip * RATE)
  const count = Math.ceil((buffer.length - from) / step)
  const out = new Float32Array(clamp(count, 0, CHUNK * PEAKS))
  for (let c = 0; c < buffer.numberOfChannels; c++) {
    const data = buffer.getChannelData(c)
    for (let i = 0; i < out.length; i++) {
      const end = Math.min(data.length, from + (i + 1) * step)
      for (let j = from + i * step; j < end; j++)
        out[i] = Math.max(out[i], Math.abs(data[j]))
    }
  }
  return out
}

/** Further apart than this and the sound jumps to where the picture is. */
const DRIFT = 0.08
/** Sound can't start right now, only very soon. */
const SOON = 0.02

/** The sound of an open clip. */
class Player {
  ctx = new AudioContext({ sampleRate: RATE })
  out = new Map<ChannelId, GainNode>()
  /** By track and number. Silent ones are null. */
  private chunks = new Map<string, Sound | null>()
  private loading = new Map<string, Promise<Sound>>()
  private playing = new Map<string, AudioBufferSourceNode>()
  /** Clip time minus the audio clock. */
  private offset = 0
  /** Where the picture was last. */
  private at = 0
  private load: (id: ChannelId, from: number) => Promise<ArrayBuffer>

  constructor(load: Player["load"]) {
    this.load = load
    for (const id of CHANNEL_IDS) {
      const g = this.ctx.createGain()
      g.connect(this.ctx.destination)
      this.out.set(id, g)
    }
  }

  /** Loads a chunk, and keeps it if it is close to the picture. */
  get(id: ChannelId, n: number) {
    const key = `${id} ${n}`
    const mine =
      this.loading.get(key) ??
      this.load(id, n * CHUNK)
        .then(async (raw) => {
          const skip = new DataView(raw).getUint32(0, true) / RATE
          const buffer = await this.ctx.decodeAudioData(raw.slice(4))
          this.keep(id, key, { buffer, skip })
          return { buffer, skip }
        })
        .finally(() => this.loading.delete(key))
    this.loading.set(key, mine)
    return mine
  }

  private keep(id: ChannelId, key: string, sound: Sound) {
    // Silence is not worth the memory.
    const silent = peaksOf(sound).every((v) => v < 0.0005)
    this.chunks.set(key, silent ? null : sound)
    const far = (key: string) =>
      Math.abs((Number(key.split(" ")[1]) + 0.5) * CHUNK - this.at)
    const kept = [...this.chunks]
      .filter(([k, s]) => s && k.startsWith(id))
      .map(([k]) => k)
      .sort((a, b) => far(a) - far(b))
    for (const k of kept.slice(KEEP)) this.chunks.delete(k)
  }

  stop() {
    this.playing.forEach((s) => s.stop())
    this.playing.clear()
  }

  /** Plays what belongs to this moment, for these tracks. */
  follow(t: number, length: number, tracks: Iterable<ChannelId>) {
    const { ctx } = this
    this.at = t
    if (Math.abs(this.offset + ctx.currentTime - t) >= DRIFT) {
      this.stop()
      void ctx.resume()
      this.offset = t - ctx.currentTime
    }
    const soon = this.offset + ctx.currentTime + SOON
    const now = Math.floor(soon / CHUNK)
    for (const id of tracks)
      for (const n of [now, now + 1]) {
        const key = `${id} ${n}`
        const start = n * CHUNK
        if (start >= length || this.playing.has(key)) continue
        const sound = this.chunks.get(key)
        if (sound === undefined && !this.loading.has(key))
          this.get(id, n).catch((e) => console.error("No sound", e))
        if (!sound) continue
        const from = Math.max(soon, start)
        const node = ctx.createBufferSource()
        node.buffer = sound.buffer
        node.connect(this.out.get(id)!)
        node.start(
          from - this.offset,
          from - start + sound.skip,
          start + CHUNK - from
        )
        node.onended = () => {
          if (this.playing.get(key) === node) this.playing.delete(key)
        }
        this.playing.set(key, node)
      }
  }
}

/**
 * Plays the separate tracks of a clip along with its (muted) video, so their
 * volumes can be changed. `gains` are 0 and up.
 */
export function useSound(
  clip: Clip,
  video: RefObject<HTMLVideoElement | null>,
  gains: Record<ChannelId, number>
) {
  const [peaks, setPeaks] = useState<Peaks>({})
  const player = useRef<Player | null>(null)
  /** Clips can lack a track, which is fine. */
  const tracks = useRef(new Set<ChannelId>())

  const { src, length } = clip
  const path = useRef(clip.path)
  useEffect(() => {
    path.current = clip.path
  })

  useEffect(() => {
    if (!src) return
    const mine = new Player((id, from) =>
      invoke<ArrayBuffer>("clips_sound", {
        path: path.current,
        name: TRACK[id],
        from,
        length: CHUNK,
      })
    )
    player.current = mine
    const found = (tracks.current = new Set())
    let gone = false
    // Goes through all of it once, for the waveforms.
    for (const id of CHANNEL_IDS)
      void (async () => {
        const all = new Float32Array(Math.ceil(length * PEAKS) + 1)
        for (let n = 0; n * CHUNK < length; n++) {
          const part = peaksOf(await mine.get(id, n))
          if (gone) return
          found.add(id)
          const at = n * CHUNK * PEAKS
          all.set(part.subarray(0, all.length - at), at)
          // A new view, so that React sees a change.
          setPeaks((p) => ({ ...p, [id]: all.subarray(0) }))
        }
      })().catch((e) => {
        if (!gone) console.info(`No ${id} track`, e)
      })
    return () => {
      gone = true
      player.current = null
      void mine.ctx.close()
    }
    // A renamed clip has a new address but the same sound.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [clip.id])

  useEffect(() => {
    const p = player.current
    if (!p) return
    for (const [id, g] of p.out)
      g.gain.setTargetAtTime(gains[id], p.ctx.currentTime, 0.01)
  })

  const stop = () => player.current?.stop()

  /** Call often while playing: keeps the sound with the picture. */
  const follow = () => {
    const [p, v] = [player.current, video.current]
    if (!p || !v) return
    if (v.paused || v.seeking || v.readyState < 3) p.stop()
    else p.follow(v.currentTime, length, tracks.current)
  }

  return { peaks, follow, stop }
}

const FRAMES = 24
/** For one screen of the timeline when zoomed in. */
const CLOSE_UP = 12

type Picture = { t: number; url: string }

/** Small pictures for the timeline: some of the whole clip, and more of the
 * stretch that is on screen. */
export function useFilm(clip: Clip, start: number, end: number) {
  const [film, setFilm] = useState<Picture[]>([])
  const wanted = useRef<number[]>([])
  const work = useRef<(() => void) | null>(null)
  const { src, length } = clip

  useEffect(() => {
    if (!src) return
    let gone = false
    let busy = false
    const video = document.createElement("video")
    video.crossOrigin = "anonymous"
    video.muted = true
    video.preload = "auto"
    video.src = src
    const canvas = document.createElement("canvas")
    const pen = canvas.getContext("2d")!
    const have = new Set<number>()
    const all = Array.from({ length: FRAMES }, (_, i) =>
      Number((((i + 0.5) / FRAMES) * length).toFixed(2))
    )
    const run = async () => {
      if (busy) return
      busy = true
      for (;;) {
        // What is on screen goes first.
        const t = [...wanted.current, ...all].find((t) => !have.has(t))
        if (t === undefined || gone) break
        have.add(t)
        await new Promise((done, fail) => {
          video.onseeked = done
          video.onerror = fail
          video.currentTime = t
        })
        if (gone) break
        canvas.height = 96
        canvas.width = Math.round(
          (96 * video.videoWidth) / (video.videoHeight || 1)
        )
        pen.drawImage(video, 0, 0, canvas.width, canvas.height)
        const url = canvas.toDataURL("image/jpeg", 0.7)
        setFilm((f) => [...f, { t, url }].sort((a, b) => a.t - b.t))
      }
      busy = false
    }
    work.current = () =>
      void run().catch((e) => {
        busy = false
        if (!gone) console.error("No pictures for the timeline", e)
      })
    work.current()
    return () => {
      gone = true
      work.current = null
      video.removeAttribute("src")
      video.load()
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [clip.id])

  useEffect(() => {
    // Not while still zooming or scrolling.
    const timer = setTimeout(() => {
      // On a fixed grid, so scrolling back finds the same ones.
      const step = 2 ** Math.floor(Math.log2((end - start) / CLOSE_UP))
      const times = []
      if (end - start < length * 0.9)
        for (let i = Math.floor(start / step); (i + 0.5) * step < end; i++)
          times.push(Number(((i + 0.5) * step).toFixed(2)))
      wanted.current = times
      work.current?.()
    }, 200)
    return () => clearTimeout(timer)
  }, [start, end, length])

  /** The picture closest to a time. */
  return useCallback(
    (t: number) => {
      let best: Picture | undefined
      for (const p of film)
        if (!best || Math.abs(p.t - t) <= Math.abs(best.t - t)) best = p
      return best?.url
    },
    [film]
  )
}
