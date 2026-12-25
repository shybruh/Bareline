import { memo, useEffect, useMemo, useRef, useState } from "react"
import {
  ArrowLeft,
  ChevronsRightLeft,
  Crosshair,
  GripVertical,
  Maximize2,
  Minimize2,
  Pause,
  Play,
  Plus,
  Scissors,
  SplitSquareHorizontal,
  Trash2,
  Undo2,
  Volume2,
  VolumeX,
  ZoomIn,
} from "lucide-react"
import { isTauri } from "@tauri-apps/api/core"
import { getCurrentWindow } from "@tauri-apps/api/window"
import { toast } from "sonner"
import { Button } from "@/components/ui/button"
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu"
import { Slider } from "@/components/ui/slider"
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip"
import { dragOut } from "@/lib/clips"
import { clamp } from "@/lib/dsp"
import { useClock } from "@/lib/live"
import {
  CHANNEL_IDS,
  channelColor,
  fmtTime,
  type ChannelId,
  type Clip,
} from "@/lib/mock"
import {
  aroundKills,
  fromJoined,
  moveEdge,
  playable,
  restore,
  split,
  toJoined,
  total,
  whole,
  type Segment,
} from "@/lib/segments"
import { PEAKS, useFilm, useSound, type Peaks } from "@/lib/player"
import { cn } from "@/lib/utils"
import { Scene } from "./scene"

const NAMES: Record<ChannelId, string> = {
  game: "Game",
  chat: "Chat",
  media: "Media",
  mic: "Mic",
}

const lanesOf = (clip: Clip): readonly ChannelId[] =>
  clip.mixed ? ["game"] : CHANNEL_IDS
const nameOf = (clip: Clip, id: ChannelId) => (clip.mixed ? "Sound" : NAMES[id])
const colorOf = (clip: Clip, id: ChannelId) =>
  clip.mixed ? "var(--muted-foreground)" : channelColor(id)

type Mix = Record<ChannelId, { volume: number; muted: boolean }>

const BARS = 420

/** Heights in the timeline, in full screen and otherwise. */
const SMALL = { "--film": "28px", "--lane": "14px" } as React.CSSProperties
const NORMAL = { "--film": "40px", "--lane": "24px" } as React.CSSProperties

/** Waveform for one stretch of the clip. `view` is how many seconds the timeline shows. */
const Wave = memo(function Wave({
  id,
  clip,
  start,
  end,
  view,
  gain,
  peaks,
}: {
  id: ChannelId
  peaks?: Float32Array
  clip: Clip
  start: number
  end: number
  view: number
  gain: number
}) {
  const gap = view / BARS
  let d = ""
  for (let i = Math.ceil(start / gap); i * gap < end; i++) {
    const t = i * gap
    const noise = Math.abs(Math.sin(i * 12.99 + id.length * 78.2) * 43758.5) % 1
    let a = 0.1
    if (id === "game")
      a =
        0.14 +
        0.16 * noise +
        (clip.kills.some((k) => t > k - 0.8 && t < k + 0.4) ? 0.5 : 0) *
          (0.5 + noise / 2)
    if (id === "chat") a = Math.sin(t * 0.55) > 0.25 ? 0.2 + 0.6 * noise : 0.03
    if (id === "media") a = 0.3 + 0.35 * noise
    if (id === "mic")
      a = Math.sin(t * 0.4 + 2.4) > 0.45 ? 0.25 + 0.65 * noise : 0.02
    if (clip.src) {
      a = 0
      const from = Math.floor(t * PEAKS)
      const to = Math.max(from + 1, Math.floor((t + gap) * PEAKS))
      for (let j = from; j < to; j++) a = Math.max(a, peaks?.[j] ?? 0)
      // Quiet sound would be invisible otherwise.
      a = Math.sqrt(a)
    }
    const h = clamp(a * gain * 18, 0.4, 19)
    d += `M${(t - start).toFixed(3)} ${(20 - h).toFixed(1)}V${(20 + h).toFixed(1)}`
  }
  return (
    <svg
      viewBox={`0 0 ${end - start} 40`}
      preserveAspectRatio="none"
      className="h-full w-full"
      aria-hidden
    >
      <path
        d={d}
        stroke={colorOf(clip, id)}
        strokeWidth={1.5}
        vectorEffect="non-scaling-stroke"
      />
    </svg>
  )
})

/** Video and audio lanes for one stretch of the clip. */
const Lanes = memo(function Lanes({
  clip,
  start,
  end,
  view,
  mix,
  peaks,
  film,
}: {
  clip: Clip
  peaks: Peaks
  film: (t: number) => string | undefined
  start: number
  end: number
  view: number
  mix: Mix
}) {
  const frames = Math.max(1, Math.round((12 * (end - start)) / view))
  return (
    <div className="flex flex-col gap-0.5">
      <div className="flex h-(--film)">
        {Array.from({ length: frames }, (_, i) =>
          clip.src ? (
            <div
              key={i}
              className="h-full min-w-0 flex-1 bg-muted bg-cover bg-center"
              style={{
                backgroundImage: `url(${film(start + ((i + 0.5) / frames) * (end - start)) ?? ""})`,
              }}
            />
          ) : (
            <Scene key={i} clip={clip} className="h-full min-w-0 flex-1" />
          )
        )}
      </div>
      {lanesOf(clip).map((id) => (
        <div
          key={id}
          className={cn(
            "h-(--lane) overflow-hidden transition-opacity",
            mix[id].muted && "opacity-25"
          )}
          style={{
            background: `color-mix(in oklch, ${colorOf(clip, id)} 13%, transparent)`,
          }}
        >
          <Wave
            id={id}
            clip={clip}
            start={start}
            end={end}
            view={view}
            gain={mix[id].volume / 100}
            peaks={peaks[id]}
          />
        </div>
      ))}
    </div>
  )
})

const tickStep = (view: number) =>
  [0.5, 1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 1200].find(
    (n) => view / n <= 8
  ) ?? 3600

/** The shortest stretch the timeline can show, in seconds. */
const CLOSEST = 2

export type ExportClip = (
  clip: Clip,
  parts: Segment[],
  volumes: number[],
  limit: number | null,
  onProgress: (p: number) => void
) => Promise<string | null>

/** What was changed in a clip, for when it is opened again. */
type Draft = {
  segments: Segment[]
  history: Segment[][]
  pad: number[]
  auto: boolean
  mix: Mix
  joined: boolean
}
const drafts = new Map<string, Draft>()

/** In MB. Discord takes 10 for free. */
const LIMITS = [10, 50, 100]

export function ClipEditor({
  clip,
  onBack,
  onRename,
  exportClip,
}: {
  clip: Clip
  onBack: () => void
  onRename: (t: string) => void
  exportClip: ExportClip
}) {
  const [draft] = useState(() => drafts.get(clip.id))
  const [segments, setSegments] = useState<Segment[]>(
    () => draft?.segments ?? whole(clip.length)
  )
  const [history, setHistory] = useState<Segment[][]>(draft?.history ?? [])
  const [selected, setSelected] = useState<number | null>(null)
  const [time, setTime] = useState(0)
  const [playing, setPlaying] = useState(false)
  const [pad, setPad] = useState(draft?.pad ?? [3, 2])
  const [auto, setAuto] = useState(draft?.auto ?? false)
  const [mix, setMix] = useState<Mix>(
    draft?.mix ?? {
      game: { volume: 100, muted: false },
      chat: { volume: 100, muted: false },
      media: { volume: 100, muted: false },
      mic: { volume: 100, muted: false },
    }
  )
  const [joined, setJoined] = useState(draft?.joined ?? false)
  useEffect(() => {
    drafts.set(clip.id, { segments, history, pad, auto, mix, joined })
  }, [clip.id, segments, history, pad, auto, mix, joined])
  // Holds the zoom still while an edge is dragged in the joined timeline.
  const [held, setHeld] = useState<number | null>(null)
  const edgeDrag = useRef({ x: 0, t: 0 })
  /** Where the scroll handle was grabbed. */
  const bar = useRef(0)
  const [progress, setProgress] = useState<number | null>(null)
  /** The finished export, and what went into it. */
  const [made, setMade] = useState<{
    path: string
    segments: Segment[]
    mix: Mix
  } | null>(null)
  const done =
    made?.segments === segments && made.mix === mix ? made.path : null
  const [big, setBig] = useState(false)
  /** Times are places in the timeline. */
  const [frame, setFrame] = useState({ zoom: 1, from: 0 })
  const lane = useRef<HTMLDivElement>(null)
  const video = useRef<HTMLVideoElement>(null)
  const [title, setTitle] = useState(clip.title)
  const sound = useSound(
    clip,
    video,
    Object.fromEntries(
      CHANNEL_IDS.map((id) => [id, mix[id].muted ? 0 : mix[id].volume / 100])
    ) as Record<ChannelId, number>
  )

  const len = clip.length
  const kept = total(segments)
  /** Everything there is, and the part of it on screen. */
  const view = joined ? Math.max(held ?? 0, kept) : len
  const closest = Math.max(1, view / CLOSEST)
  const zoom = clamp(frame.zoom, 1, closest)
  const span = view / zoom
  const from = clamp(frame.from, 0, view - span)
  const wide = (v: number) => `${(v / span) * 100}%`
  const pct = (v: number) => wide(v - from)
  /** Clip time to timeline position. */
  const place = (t: number) => (joined ? toJoined(segments, t) : t)
  const playhead =
    place(time) ?? toJoined(segments, playable(segments, time) ?? -1) ?? kept

  /** Zooms while what is at this share of the width stays there. */
  const zoomTo = (z: number, at?: number) => {
    const next = clamp(z, 1, closest)
    const here = (playhead - from) / span
    const still = at ?? (here >= 0 && here <= 1 ? here : 0.5)
    setFrame({ zoom: next, from: from + still * (span - view / next) })
  }
  const hide = zoom > 1 && "overflow-x-clip"
  const pan = (by: number) => setFrame({ zoom, from: from + by })

  /** What is drawn, piece by piece, so only what is on screen costs anything. */
  const runs = joined
    ? segments.map((s) => ({ ...s, at: place(s.start) ?? 0 }))
    : [{ id: 0, start: 0, end: len, at: 0 }]
  const first = Math.floor(from / span)
  const tiles = (run: (typeof runs)[number]) =>
    [first, first + 1].flatMap((i) => {
      const a = Math.max(run.at, i * span) - run.at
      const b = Math.min(run.at + run.end - run.start, (i + 1) * span) - run.at
      return b > a + 1e-6
        ? [{ i, a, start: run.start + a, end: run.start + b }]
        : []
    })
  const shown = runs.flatMap(tiles)
  const film = useFilm(
    clip,
    zoom > 1 && shown.length ? shown[0].start : 0,
    zoom > 1 && shown.length ? shown[shown.length - 1].end : len
  )

  const gaps = useMemo(() => {
    const out: { start: number; end: number }[] = []
    let at = 0
    for (const s of segments) {
      if (s.start > at + 0.01) out.push({ start: at, end: s.start })
      at = s.end
    }
    if (at < len - 0.01) out.push({ start: at, end: len })
    return out
  }, [segments, len])

  const remember = () => setHistory((h) => [...h.slice(-49), segments])
  const edit = (next: Segment[]) => {
    remember()
    setSegments(next)
    setAuto(false)
  }
  const undo = () => {
    if (!history.length) return
    setSegments(history[history.length - 1])
    setHistory(history.slice(0, -1))
    setAuto(false)
  }
  const removeSelected = () => {
    if (selected === null || segments.length < 2) return
    edit(segments.filter((s) => s.id !== selected))
    setSelected(null)
  }
  const cutDead = () => {
    edit(aroundKills(clip.kills, len, pad[0], pad[1]))
    setSelected(null)
    setAuto(true)
  }
  const changePad = (p: number[]) => {
    setPad(p)
    if (auto) setSegments(aroundKills(clip.kills, len, p[0], p[1]))
  }

  /** Moves the picture too, which a real clip needs to be told. */
  const seek = (t: number) => {
    setTime(t)
    if (video.current) video.current.currentTime = t
  }
  /** By this many seconds of the timeline. */
  const jump = (by: number) => {
    const to = clamp(playhead + by, 0, view)
    seek(joined ? fromJoined(segments, to) : to)
  }
  const toggle = () => {
    const from = playable(segments, time) ?? segments[0].start
    if (!playing && from !== time) seek(from)
    if (playing) video.current?.pause()
    else void video.current?.play()
    if (playing) sound.stop()
    setPlaying(!playing)
  }

  useClock(playing || progress !== null, (dt) => {
    // Only pretend in a plain browser.
    if (progress !== null && !clip.src) {
      const p = progress + dt * 60
      if (p >= 100) {
        setProgress(null)
        setMade({ path: "example", segments, mix })
        toast.success("Exported")
      } else setProgress(p)
    }
    if (!playing) return
    const v = video.current
    if (v?.seeking) return
    const now = v ? v.currentTime : time + dt
    const next = v?.ended ? null : playable(segments, now)
    const to = next !== null && place(next)
    // Turns the page, unless the user is looking elsewhere.
    if (to && to > from + span && playhead <= from + span && playhead >= from)
      setFrame({ zoom, from: to - span * 0.05 })
    if (next === null) {
      v?.pause()
      sound.stop()
      setPlaying(false)
      // Exactly the end, so the next Play starts over.
      setTime(segments[segments.length - 1].end)
    } else if (v && next !== now) seek(next)
    else {
      setTime(next)
      sound.follow()
    }
  })

  const startExport = async (limit: number | null) => {
    setMade(null)
    setProgress(0)
    if (!clip.src) return
    const volumes = CHANNEL_IDS.map((id) =>
      mix[id].muted ? 0 : mix[id].volume / 100
    )
    const path = await exportClip(clip, segments, volumes, limit, (p) =>
      setProgress(p * 100)
    )
    if (path) setMade({ path, segments, mix })
    setProgress(null)
  }

  useEffect(() => {
    if (!big || !isTauri()) return
    const full = (on: boolean) =>
      getCurrentWindow()
        .setFullscreen(on)
        .catch((e) => console.error("No full screen", e))
    void full(true)
    // Also when leaving the page.
    return () => void full(false)
  }, [big])

  const timeAt = (clientX: number) => {
    const r = lane.current!.getBoundingClientRect()
    const v = from + clamp((clientX - r.left) / r.width, 0, 1) * span
    return joined ? fromJoined(segments, v) : v
  }
  const mixTrack = (id: ChannelId, p: Partial<Mix[ChannelId]>) =>
    setMix((m) => ({ ...m, [id]: { ...m[id], ...p } }))

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const el = e.target as HTMLElement
      if (el.closest("input, [role=slider], [role=menu]")) return
      if (e.key === " " && !el.closest("button")) toggle()
      else if (e.key.toLowerCase() === "s" && !e.ctrlKey)
        edit(split(segments, time))
      else if (e.key === "Delete") removeSelected()
      else if (e.key.toLowerCase() === "z" && e.ctrlKey) undo()
      else if (e.key.toLowerCase() === "f" && !e.ctrlKey) setBig(!big)
      else if (e.key === "Escape") {
        if (big) setBig(false)
        else onBack()
      } else if (e.key === "ArrowLeft") jump(e.shiftKey ? -1 / 60 : -2)
      else if (e.key === "ArrowRight") jump(e.shiftKey ? 1 / 60 : 2)
      else if (e.key === "+" || e.key === "=") zoomTo(zoom * 1.5)
      else if (e.key === "-") zoomTo(zoom / 1.5)
      else return
      e.preventDefault()
    }
    window.addEventListener("keydown", onKey)
    return () => window.removeEventListener("keydown", onKey)
  })

  const wheel = useRef<(e: WheelEvent) => void>(null)
  useEffect(() => {
    wheel.current = (e) => {
      e.preventDefault()
      const r = lane.current!.getBoundingClientRect()
      const across = e.shiftKey ? e.deltaY || e.deltaX : e.deltaX
      if (across) pan((across / r.width) * span)
      else
        zoomTo(zoom * 1.25 ** (-e.deltaY / 100), (e.clientX - r.left) / r.width)
    }
  })
  useEffect(() => {
    const el = lane.current!
    // React's own handler couldn't keep the page from scrolling.
    const on = (e: WheelEvent) => wheel.current?.(e)
    el.addEventListener("wheel", on, { passive: false })
    return () => el.removeEventListener("wheel", on)
  }, [])

  const step = tickStep(span)
  const ticks = Array.from(
    { length: Math.floor(span / step) + 2 },
    (_, i) => (Math.floor(from / step) + i) * step
  ).filter((t) => t >= from && t < from + span * 0.96)

  return (
    <div
      className={cn(
        "flex flex-col bg-background",
        big ? "fixed inset-0 z-40" : "h-full"
      )}
      style={big ? SMALL : NORMAL}
    >
      <header
        className={cn("flex items-center gap-2 px-4 py-2", big && "hidden")}
      >
        <Button
          variant="ghost"
          size="icon"
          aria-label="Back to clips"
          onClick={onBack}
        >
          <ArrowLeft />
        </Button>
        <input
          aria-label="Clip name"
          value={title}
          onChange={(e) => setTitle(e.target.value)}
          onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
          onBlur={() => {
            if (!title.trim()) setTitle(clip.title)
            else if (title !== clip.title) onRename(title)
          }}
          className="h-8 min-w-0 flex-1 rounded-md bg-transparent px-2 text-lg font-semibold outline-none hover:bg-muted focus:bg-muted"
        />
        <span className="px-2 text-sm text-muted-foreground tabular-nums">
          {kept < len - 0.05 && <>{fmtTime(len)} → </>}
          <span className="text-foreground">{fmtTime(kept)}</span>
        </span>
        {done && (
          <Button
            variant="secondary"
            className="cursor-grab touch-none"
            {...dragOut(done)}
          >
            <GripVertical /> Drag to share
          </Button>
        )}
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <Button className="w-28 tabular-nums" disabled={progress !== null}>
              {progress === null ? "Export" : `${Math.round(progress)}%`}
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end">
            {LIMITS.map((mb) => (
              <DropdownMenuItem key={mb} onSelect={() => void startExport(mb)}>
                {mb} MB
              </DropdownMenuItem>
            ))}
            <DropdownMenuItem onSelect={() => void startExport(null)}>
              Full quality
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
      </header>

      <div
        className={cn(
          "flex min-h-0 flex-1 justify-center bg-well",
          !big && "px-4 py-2"
        )}
      >
        <button
          type="button"
          onClick={toggle}
          aria-label={playing ? "Pause" : "Play"}
          className={cn(
            "relative aspect-video h-full max-w-full overflow-hidden outline-none focus-visible:ring-3 focus-visible:ring-ring/50",
            !big && "rounded-md"
          )}
        >
          {clip.src ? (
            <video
              ref={video}
              src={clip.src}
              preload="auto"
              muted
              // Renaming loads the file again, so go back to where we were.
              onLoadedMetadata={(e) => {
                e.currentTarget.currentTime = time
                if (playing) void e.currentTarget.play()
              }}
              className="h-full w-full bg-black"
            />
          ) : (
            <Scene clip={clip} className="h-full w-full" />
          )}
        </button>
      </div>

      <div className="flex items-center gap-1.5 px-4 pt-2 pb-1">
        <Button
          variant="secondary"
          size="icon"
          aria-label={playing ? "Pause" : "Play"}
          onClick={toggle}
        >
          {playing ? <Pause /> : <Play />}
        </Button>
        <span className="w-28 px-2 text-sm tabular-nums">
          {fmtTime(playhead, true)}
          <span className="text-muted-foreground">
            {" "}
            / {fmtTime(joined ? kept : len)}
          </span>
        </span>
        {(
          [
            [
              "Split",
              "S",
              SplitSquareHorizontal,
              () => edit(split(segments, time)),
              false,
            ],
            [
              "Remove",
              "Del",
              Trash2,
              removeSelected,
              selected === null || segments.length < 2,
            ],
            ["Undo", "Ctrl+Z", Undo2, undo, history.length === 0],
            [
              big ? "Exit full screen" : "Full screen",
              "F",
              big ? Minimize2 : Maximize2,
              () => setBig(!big),
              false,
            ],
          ] as const
        ).map(([label, keys, Icon, run, disabled]) => (
          <Tooltip key={label}>
            <TooltipTrigger asChild>
              <Button
                variant="ghost"
                size="icon"
                aria-label={label}
                disabled={disabled}
                onClick={run}
              >
                <Icon />
              </Button>
            </TooltipTrigger>
            <TooltipContent>
              {label} ({keys})
            </TooltipContent>
          </Tooltip>
        ))}

        <div className="ml-1 flex items-center gap-2 text-muted-foreground">
          <ZoomIn className="size-4" />
          <Slider
            aria-label="Zoom"
            className="w-16 xl:w-20"
            min={0}
            max={1}
            step={0.01}
            value={[closest > 1 ? Math.log(zoom) / Math.log(closest) : 0]}
            onValueChange={([v]) => zoomTo(closest ** v)}
          />
        </div>

        <div className="ml-auto flex items-center gap-5">
          {(["Before", "After"] as const).map((label, i) => (
            <div
              key={label}
              className="flex items-center gap-2.5 text-xs text-muted-foreground"
            >
              {label}
              <Slider
                aria-label={`Seconds ${label.toLowerCase()} each kill`}
                className="w-16 xl:w-20"
                min={0.5}
                max={10}
                step={0.5}
                value={[pad[i]]}
                onValueChange={([v]) =>
                  changePad(i ? [pad[0], v] : [v, pad[1]])
                }
              />
              <span className="w-8 text-foreground tabular-nums">
                {pad[i]}s
              </span>
            </div>
          ))}
          <Button
            variant="secondary"
            disabled={!clip.kills.length}
            onClick={cutDead}
          >
            <Scissors /> Cut dead space
          </Button>
          <Button
            variant={joined ? "default" : "secondary"}
            className="-ml-3"
            aria-pressed={joined}
            title={joined ? "Show the cut parts again" : "Close the gaps"}
            disabled={!joined && gaps.length === 0}
            onClick={() => {
              seek(playable(segments, time) ?? segments[0].start)
              setJoined(!joined)
              setFrame({ zoom: 1, from: 0 })
            }}
          >
            <ChevronsRightLeft /> Join
          </Button>
        </div>
      </div>

      <div className="grid grid-cols-[13rem_minmax(0,1fr)] px-4 pb-3 select-none">
        <div className="flex flex-col gap-0.5 pt-5">
          <div className="h-(--film)" />
          {lanesOf(clip).map((id) => {
            const name = nameOf(clip, id)
            const { volume, muted } = mix[id]
            return (
              <div
                key={id}
                className={cn(
                  "mr-3 flex h-(--lane) items-center gap-2",
                  big ? "text-[11px]" : "text-xs",
                  muted && "text-muted-foreground"
                )}
              >
                <span className="w-10 font-medium">{name}</span>
                <Slider
                  aria-label={`${name} volume`}
                  className={cn("flex-1", muted && "opacity-40")}
                  min={0}
                  max={200}
                  step={5}
                  value={[volume]}
                  onValueChange={([v]) =>
                    mixTrack(id, { volume: v, muted: false })
                  }
                  onDoubleClick={() => mixTrack(id, { volume: 100 })}
                />
                <span className="w-9 text-right text-muted-foreground tabular-nums">
                  {volume}%
                </span>
                <button
                  type="button"
                  aria-pressed={muted}
                  aria-label={muted ? `Unmute ${name}` : `Mute ${name}`}
                  onClick={() => mixTrack(id, { muted: !muted })}
                  className="grid h-full w-6 shrink-0 place-items-center rounded-sm text-muted-foreground outline-none hover:bg-muted hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring"
                >
                  {muted ? (
                    <VolumeX className="size-3.5" />
                  ) : (
                    <Volume2 className="size-3.5" />
                  )}
                </button>
              </div>
            )
          })}
        </div>

        <div
          ref={lane}
          className="relative touch-none"
          onPointerDown={(e) => {
            if ((e.target as HTMLElement).closest("[data-edge], [data-gap]"))
              return
            e.currentTarget.setPointerCapture(e.pointerId)
            const t = timeAt(e.clientX)
            seek(t)
            setSelected(
              segments.find((s) => t >= s.start && t <= s.end)?.id ?? null
            )
          }}
          onPointerMove={(e) =>
            e.currentTarget.hasPointerCapture(e.pointerId) &&
            seek(timeAt(e.clientX))
          }
        >
          <div
            className={cn(
              "relative h-5 text-[11px] text-muted-foreground tabular-nums",
              hide
            )}
          >
            {ticks.map((t) => (
              <span
                key={t}
                className="absolute top-0 border-l pl-1.5"
                style={{ left: pct(t) }}
              >
                {fmtTime(t, step < 1)}
              </span>
            ))}
          </div>
          <div
            className={cn("relative", hide)}
            style={{
              height: `calc(var(--film) + ${lanesOf(clip).length} * (var(--lane) + 2px))`,
            }}
          >
            {runs.map((run) => (
              <div
                key={run.id}
                className="absolute inset-y-0 overflow-hidden rounded-md"
                style={{ left: pct(run.at), width: wide(run.end - run.start) }}
              >
                {tiles(run).map((t) => (
                  <div
                    key={t.i}
                    className="absolute inset-y-0"
                    style={{
                      left: `${(t.a / (run.end - run.start)) * 100}%`,
                      width: `${((t.end - t.start) / (run.end - run.start)) * 100}%`,
                    }}
                  >
                    <Lanes
                      clip={clip}
                      start={t.start}
                      end={t.end}
                      view={span}
                      mix={mix}
                      peaks={sound.peaks}
                      film={film}
                    />
                  </div>
                ))}
              </div>
            ))}
            {!joined &&
              gaps.map((g) => (
                <button
                  key={g.start}
                  type="button"
                  data-gap
                  aria-label={`Restore ${fmtTime(g.start)} to ${fmtTime(g.end)}`}
                  onClick={() => edit(restore(segments, g.start, g.end))}
                  className="group absolute inset-y-0 grid place-items-center bg-background/85 outline-none hover:bg-background/70 focus-visible:bg-background/70"
                  style={{ left: pct(g.start), width: wide(g.end - g.start) }}
                >
                  <Plus className="size-4 opacity-0 group-hover:opacity-100 group-focus-visible:opacity-100" />
                </button>
              ))}

            {segments.map((s) => (
              <div
                key={s.id}
                className="pointer-events-none absolute inset-y-0"
                style={{
                  left: pct(place(s.start) ?? 0),
                  width: wide(s.end - s.start),
                }}
              >
                <div
                  className={cn(
                    "absolute inset-0 rounded-md border-2",
                    s.id === selected
                      ? "border-foreground"
                      : "border-foreground/35"
                  )}
                />
                {(["start", "end"] as const).map((edge) => (
                  <div
                    key={edge}
                    data-edge
                    className={cn(
                      "pointer-events-auto absolute inset-y-0 w-2.5 cursor-ew-resize",
                      edge === "start" ? "left-0" : "right-0"
                    )}
                    onPointerDown={(e) => {
                      e.currentTarget.setPointerCapture(e.pointerId)
                      remember()
                      setSelected(s.id)
                      setAuto(false)
                      edgeDrag.current = { x: e.clientX, t: s[edge] }
                      if (joined) setHeld(kept)
                    }}
                    onLostPointerCapture={() => setHeld(null)}
                    onPointerMove={(e) => {
                      if (!e.currentTarget.hasPointerCapture(e.pointerId))
                        return
                      e.stopPropagation()
                      const { x, t: old } = edgeDrag.current
                      const t =
                        old +
                        ((e.clientX - x) / lane.current!.clientWidth) * span
                      setSegments((all) => moveEdge(all, s.id, edge, t, len))
                    }}
                  />
                ))}
              </div>
            ))}

            <div className="pointer-events-none absolute inset-x-0 top-0 h-(--film)">
              {clip.kills
                .filter((k) => place(k) !== null)
                .map((k) => (
                  <button
                    key={k}
                    type="button"
                    data-gap
                    aria-label={`Go to kill at ${fmtTime(k, true)}`}
                    onClick={() => seek(Math.max(0, k - 1))}
                    className="pointer-events-auto absolute top-1/2 grid size-5 -translate-1/2 place-items-center rounded-full bg-foreground text-background shadow-md outline-none hover:scale-110 focus-visible:ring-3 focus-visible:ring-ring/60"
                    style={{ left: pct(place(k)!) }}
                  >
                    <Crosshair className="size-3" />
                  </button>
                ))}
            </div>
          </div>

          {playhead >= from && playhead <= from + span && (
            <div
              className="pointer-events-none absolute inset-y-0 w-0.5 -translate-x-1/2 bg-foreground"
              style={{ left: pct(playhead) }}
            />
          )}

          {zoom > 1 && (
            <div
              data-gap
              className="absolute inset-x-0 -bottom-2.5 h-2.5 py-0.5"
              onPointerDown={(e) => {
                e.currentTarget.setPointerCapture(e.pointerId)
                const r = e.currentTarget.getBoundingClientRect()
                const at = ((e.clientX - r.left) / r.width) * view
                // A click beside the handle goes there.
                const off = at < from || at > from + span
                bar.current = off ? span / 2 : at - from
                if (off) setFrame({ zoom, from: at - span / 2 })
              }}
              onPointerMove={(e) => {
                if (!e.currentTarget.hasPointerCapture(e.pointerId)) return
                e.stopPropagation()
                const r = e.currentTarget.getBoundingClientRect()
                const at = ((e.clientX - r.left) / r.width) * view
                setFrame({ zoom, from: at - bar.current })
              }}
            >
              <div
                className="relative h-full min-w-4 rounded-full bg-muted-foreground/50 hover:bg-muted-foreground"
                style={{
                  width: `${100 / zoom}%`,
                  left: `${(from / view) * 100}%`,
                }}
              />
            </div>
          )}
        </div>
      </div>
    </div>
  )
}
