import { useEffect, useMemo, useRef, useState } from "react"
import { Plus, Power, Trash2 } from "lucide-react"
import { Knob } from "./knob"
import { Pick } from "./pick"
import {
  FMAX,
  FMIN,
  bandDb,
  clamp,
  fmtDb,
  fmtHz,
  hasGain,
  type Band,
  type BandType,
} from "@/lib/dsp"
import { spectrum, useFrame } from "@/lib/live"
import { channelColor, type ChannelId } from "@/lib/mock"
import { cn } from "@/lib/utils"

const RANGE = 15
const MAX_BANDS = 8
const SPAN = Math.log(FMAX / FMIN)
const toX = (f: number) => Math.log(f / FMIN) / SPAN
const toFreq = (x: number) => FMIN * Math.exp(clamp(x, 0, 1) * SPAN)
const toY = (db: number) => 0.5 - db / (2 * RANGE)
const toDb = (y: number) => clamp((0.5 - y) * 2 * RANGE, -RANGE, RANGE)

const TYPES: Record<BandType, string> = {
  peak: "Peak",
  lowshelf: "Low shelf",
  highshelf: "High shelf",
  lowcut: "Low cut",
  highcut: "High cut",
}

const TYPE_KEYS = Object.keys(TYPES) as BandType[]

const HZ_LINES = [50, 100, 200, 500, 1000, 2000, 5000, 10000]
const DB_LINES = [-12, -6, 0, 6, 12]

export function EqEditor({
  channel,
  bands,
  onChange,
}: {
  channel: ChannelId
  bands: Band[]
  onChange: (b: Band[]) => void
}) {
  const box = useRef<HTMLDivElement>(null)
  const live = useRef<SVGPathElement>(null)
  const [size, setSize] = useState({ w: 800, h: 300 })
  const [selected, setSelected] = useState(4)
  const color = channelColor(channel)
  const { w, h } = size

  useEffect(() => {
    const ro = new ResizeObserver(([e]) =>
      setSize({ w: e.contentRect.width, h: e.contentRect.height })
    )
    ro.observe(box.current!)
    return () => ro.disconnect()
  }, [])

  useFrame((t) => {
    let d = `M0 ${h}`
    for (let i = 0; i <= 90; i++) {
      const x = i / 90
      d += `L${(x * w).toFixed(1)} ${(h - spectrum("eq", channel, x, t) * h * 0.62).toFixed(1)}`
    }
    live.current?.setAttribute("d", `${d}L${w} ${h}Z`)
  })

  const { line, area } = useMemo(() => {
    const pts: string[] = []
    const n = 240
    for (let i = 0; i <= n; i++) {
      const f = toFreq(i / n)
      const db = bands.reduce((s, b) => s + bandDb(b, f), 0)
      pts.push(
        `${((i / n) * w).toFixed(1)} ${(toY(clamp(db, -40, 40)) * h).toFixed(1)}`
      )
    }
    const line = `M${pts.join("L")}`
    return { line, area: `${line}L${w} ${h / 2}L0 ${h / 2}Z` }
  }, [bands, w, h])

  const band = bands.find((b) => b.id === selected) ?? bands[0]
  const patch = (id: number, p: Partial<Band>) =>
    onChange(bands.map((b) => (b.id === id ? { ...b, ...p } : b)))

  const add = (freq: number, gain: number) => {
    if (bands.length >= MAX_BANDS) return
    const id = Math.max(0, ...bands.map((b) => b.id)) + 1
    onChange([...bands, { id, type: "peak", freq, gain, q: 1, on: true }])
    setSelected(id)
  }
  const remove = (id: number) => {
    const rest = bands.filter((b) => b.id !== id)
    onChange(rest)
    if (rest.length) setSelected(rest[rest.length - 1].id)
  }

  const at = (e: { clientX: number; clientY: number }) => {
    const r = box.current!.getBoundingClientRect()
    return {
      freq: toFreq((e.clientX - r.left) / r.width),
      gain: toDb((e.clientY - r.top) / r.height),
    }
  }

  const onKey = (e: React.KeyboardEvent, b: Band) => {
    const k = e.key
    if (k === "Delete" || k === "Backspace") remove(b.id)
    else if (k === "ArrowLeft")
      patch(b.id, { freq: clamp(b.freq / 1.03, FMIN, FMAX) })
    else if (k === "ArrowRight")
      patch(b.id, { freq: clamp(b.freq * 1.03, FMIN, FMAX) })
    else if (k === "ArrowUp" && hasGain(b.type))
      patch(b.id, { gain: clamp(b.gain + 0.5, -RANGE, RANGE) })
    else if (k === "ArrowDown" && hasGain(b.type))
      patch(b.id, { gain: clamp(b.gain - 0.5, -RANGE, RANGE) })
    else return
    e.preventDefault()
  }

  return (
    <div className="flex min-h-0 min-w-0 flex-1 gap-2">
      <div className="flex w-16 shrink-0 flex-col justify-center gap-3">
        {band && (
          <>
            <Knob
              label="Freq"
              value={band.freq}
              min={FMIN}
              max={FMAX}
              step={1}
              log
              color={color}
              fmt={fmtHz}
              onChange={(freq) => patch(band.id, { freq })}
            />
            <Knob
              label="Gain"
              value={band.gain}
              min={-RANGE}
              max={RANGE}
              center={0}
              reset={0}
              color={color}
              disabled={!hasGain(band.type)}
              fmt={fmtDb}
              onChange={(gain) => patch(band.id, { gain })}
            />
            <Knob
              label="Q"
              value={band.q}
              min={0.2}
              max={10}
              step={0.01}
              reset={1}
              log
              color={color}
              fmt={(v) => v.toFixed(2)}
              onChange={(q) => patch(band.id, { q })}
            />
          </>
        )}
      </div>
      <div className="flex min-w-0 flex-1 flex-col gap-2">
        <div
          ref={box}
          className="relative min-h-0 flex-1 overflow-hidden rounded-md bg-well"
          onDoubleClick={(e) => {
            const p = at(e)
            add(p.freq, p.gain)
          }}
        >
          <svg
            width={w}
            height={h}
            className="absolute inset-0 text-[0.625rem] tabular-nums"
            aria-hidden
          >
            <path ref={live} fill={color} opacity={0.1} />
            {HZ_LINES.map((f) => (
              <g key={f}>
                <line
                  x1={toX(f) * w}
                  x2={toX(f) * w}
                  y1={0}
                  y2={h}
                  className="stroke-border/60"
                />
                <text
                  x={toX(f) * w + 5}
                  y={h - 6}
                  className="fill-muted-foreground"
                >
                  {f >= 1000 ? `${f / 1000}k` : f}
                </text>
              </g>
            ))}
            {DB_LINES.map((d) => (
              <g key={d}>
                <line
                  x1={0}
                  x2={w}
                  y1={toY(d) * h}
                  y2={toY(d) * h}
                  className={
                    d === 0 ? "stroke-foreground/25" : "stroke-border/60"
                  }
                />
                <text
                  x={w - 8}
                  y={toY(d) * h - 5}
                  textAnchor="end"
                  className="fill-muted-foreground"
                >
                  {d > 0 ? `+${d}` : d}
                </text>
              </g>
            ))}
            <path d={area} fill={color} opacity={0.16} />
            <path
              d={line}
              fill="none"
              stroke={color}
              strokeWidth={2}
              strokeLinejoin="round"
            />
          </svg>
          {bands.map((b, i) => (
            <button
              key={b.id}
              type="button"
              aria-label={`Band ${i + 1}, ${TYPES[b.type]}, ${fmtHz(b.freq)}${hasGain(b.type) ? `, ${fmtDb(b.gain)}` : ""}`}
              aria-pressed={band?.id === b.id}
              className={cn(
                "absolute grid size-5 -translate-1/2 cursor-grab touch-none place-items-center rounded-full border-[1.5px] bg-well text-[0.6875rem] font-semibold tabular-nums outline-none focus-visible:ring-3 focus-visible:ring-ring/60 active:cursor-grabbing",
                !b.on && "opacity-50"
              )}
              style={{
                left: `${toX(b.freq) * 100}%`,
                top: `${toY(hasGain(b.type) ? b.gain : 0) * 100}%`,
                borderColor: color,
                ...(band?.id === b.id && {
                  background: color,
                  color: "var(--well)",
                }),
              }}
              onPointerDown={(e) => {
                setSelected(b.id)
                e.currentTarget.setPointerCapture(e.pointerId)
              }}
              onPointerMove={(e) => {
                if (!e.currentTarget.hasPointerCapture(e.pointerId)) return
                const p = at(e)
                patch(b.id, hasGain(b.type) ? p : { freq: p.freq })
              }}
              onWheel={(e) =>
                patch(b.id, {
                  q: clamp(b.q * (e.deltaY < 0 ? 1.12 : 0.89), 0.2, 10),
                })
              }
              onDoubleClick={(e) => {
                e.stopPropagation()
                patch(b.id, { gain: 0 })
              }}
              onContextMenu={(e) => {
                e.preventDefault()
                remove(b.id)
              }}
              onKeyDown={(e) => onKey(e, b)}
            >
              {i + 1}
            </button>
          ))}
        </div>
        <div className="flex h-6 shrink-0 items-center gap-1">
          {bands.map((b, i) => (
            <button
              key={b.id}
              type="button"
              aria-label={`Select band ${i + 1}`}
              aria-pressed={band?.id === b.id}
              onClick={() => setSelected(b.id)}
              className={cn(
                "size-6 rounded-sm bg-secondary text-[0.6875rem] font-semibold tabular-nums outline-none hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring",
                !b.on && "opacity-50"
              )}
              style={
                band?.id === b.id
                  ? { background: color, color: "black" }
                  : undefined
              }
            >
              {i + 1}
            </button>
          ))}
          <button
            type="button"
            aria-label="Add band"
            title="Add band"
            disabled={bands.length >= MAX_BANDS}
            onClick={() => add(1000, 0)}
            className="grid size-6 place-items-center rounded-sm text-muted-foreground outline-none hover:bg-muted hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring disabled:pointer-events-none disabled:opacity-35 [&_svg]:size-3.5"
          >
            <Plus />
          </button>
          {band && (
            <div className="ml-auto flex items-center gap-1">
              <Pick
                label="Band type"
                value={band.type}
                options={TYPE_KEYS.map((id) => ({ id, name: TYPES[id] }))}
                onChange={(v) =>
                  patch(band.id, {
                    type: v as BandType,
                  })
                }
                className="w-24"
              />
              <button
                type="button"
                aria-label="Band on"
                title={band.on ? "Turn band off" : "Turn band on"}
                aria-pressed={band.on}
                onClick={() => patch(band.id, { on: !band.on })}
                className="grid size-6 place-items-center rounded-sm text-muted-foreground outline-none hover:bg-muted hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring disabled:pointer-events-none disabled:opacity-35 aria-pressed:text-foreground [&_svg]:size-3.5"
              >
                <Power />
              </button>
              <button
                type="button"
                aria-label="Remove band"
                title="Remove band"
                onClick={() => remove(band.id)}
                className="grid size-6 place-items-center rounded-sm text-muted-foreground outline-none hover:bg-muted hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring disabled:pointer-events-none disabled:opacity-35 [&_svg]:size-3.5"
              >
                <Trash2 />
              </button>
            </div>
          )}
        </div>
      </div>
    </div>
  )
}
