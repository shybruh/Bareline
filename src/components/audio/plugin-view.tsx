import { useRef } from "react"
import { FMAX, FMIN, bandDb, clamp } from "@/lib/dsp"
import { effectGain, effectInput, spectrum, useFrame } from "@/lib/live"
import { channelColor, type ChannelId } from "@/lib/mock"
import { PLUGINS, type PluginType, type Values } from "@/lib/plugins"
import { cn } from "@/lib/utils"
import { Knob } from "./knob"

const LO = -80
const W = 200
const H = 120
const px = (db: number) => ((clamp(db, LO, 0) - LO) / -LO) * W
const py = (db: number) => H - ((clamp(db, LO, 0) - LO) / -LO) * H

type ViewProps = {
  type: PluginType
  values: Values
  channel: ChannelId
  color: string
}

const svgProps = {
  viewBox: `0 0 ${W} ${H}`,
  preserveAspectRatio: "none",
  className:
    "absolute inset-0 h-full w-full [&_*]:[vector-effect:non-scaling-stroke]",
  "aria-hidden": true,
} as const

const path = (n: number, y: (x: number) => number) => {
  let d = ""
  for (let i = 0; i <= n; i++)
    d += `${i ? "L" : "M"}${((i / n) * W).toFixed(1)} ${y(i / n).toFixed(1)}`
  return d
}

/** Input level against output level, for anything that reacts to loudness. */
function CurveView({
  type,
  values,
  channel,
  color,
  curve,
  onHandle,
  handleAt,
}: ViewProps & {
  curve: (v: Values, x: number) => number
  handleAt?: number
  onHandle?: (db: number) => void
}) {
  const dot = useRef<HTMLSpanElement>(null)
  useFrame((t) => {
    const x = effectInput(type, channel, t)
    if (!dot.current) return
    dot.current.style.left = `${(px(x) / W) * 100}%`
    dot.current.style.top = `${(py(curve(values, x)) / H) * 100}%`
  })
  const drag = (e: React.PointerEvent) => {
    const r = e.currentTarget.getBoundingClientRect()
    onHandle?.(((e.clientX - r.left) / r.width) * -LO + LO)
  }
  return (
    <>
      <svg
        {...svgProps}
        className={cn(
          svgProps.className,
          onHandle && "cursor-ew-resize touch-none"
        )}
        onPointerDown={(e) => {
          e.currentTarget.setPointerCapture(e.pointerId)
          drag(e)
        }}
        onPointerMove={(e) =>
          e.currentTarget.hasPointerCapture(e.pointerId) && drag(e)
        }
      >
        {[-60, -40, -20].map((v) => (
          <path
            key={v}
            d={`M${px(v)} 0V${H}M0 ${py(v)}H${W}`}
            className="stroke-border/60"
          />
        ))}
        <path
          d={`M0 ${H}L${W} 0`}
          className="stroke-foreground/20"
          strokeDasharray="3 4"
        />
        {handleAt !== undefined && (
          <path
            d={`M${px(handleAt)} 0V${H}`}
            className="stroke-foreground/60"
          />
        )}
        <path
          d={path(160, (x) => py(curve(values, LO - LO * x)))}
          fill="none"
          stroke={color}
          strokeWidth={2}
          strokeLinejoin="round"
        />
      </svg>
      <span
        ref={dot}
        className="pointer-events-none absolute size-2 -translate-1/2 rounded-full bg-foreground"
      />
    </>
  )
}

/** Grey is the noise being removed, colour is what gets through. */
function NoiseView({ values, channel, color }: ViewProps) {
  const noise = useRef<SVGPathElement>(null)
  const kept = useRef<SVGPathElement>(null)
  useFrame((t) => {
    const hiss = (x: number) =>
      0.2 + 0.05 * Math.sin(x * 60 + t * 9) + 0.04 * Math.sin(x * 23 - t * 6)
    const voice = (x: number) => spectrum("noisy", channel, x, t) * 0.8
    const left = 1 - values.amount / 100
    const live = effectGain("denoise") !== null
    const area = (f: (x: number) => number) =>
      `${path(50, (x) => H - f(x) * H)}V${H}H0Z`
    noise.current?.setAttribute(
      "d",
      area((x) => (live ? voice(x) : Math.max(voice(x), hiss(x))))
    )
    kept.current?.setAttribute(
      "d",
      area((x) =>
        live
          ? spectrum("clean", channel, x, t) * 0.8
          : Math.max(voice(x), hiss(x) * left)
      )
    )
  })
  return (
    <svg {...svgProps}>
      <path ref={noise} className="fill-foreground/20" />
      <path ref={kept} fill={color} />
    </svg>
  )
}

/** The dip deepens whenever an S sound goes over the threshold. */
function DeessView({ values, channel, color }: ViewProps) {
  const line = useRef<SVGPathElement>(null)
  useFrame((t) => {
    const over = effectInput("deess", channel, t * 1.7) - 6 - values.threshold
    const gain = effectGain("deess") ?? -values.range * clamp(over / 20, 0, 1)
    const band = {
      id: 0,
      type: "peak" as const,
      freq: values.freq,
      gain,
      q: 2,
      on: true,
    }
    line.current?.setAttribute(
      "d",
      path(
        120,
        (x) =>
          H * 0.25 -
          (bandDb(band, FMIN * Math.pow(FMAX / FMIN, x)) / 24) * H * 0.65
      )
    )
  })
  const x = (Math.log(values.freq / FMIN) / Math.log(FMAX / FMIN)) * W
  return (
    <svg {...svgProps}>
      <path
        d={`M0 ${H * 0.25}H${W}`}
        className="stroke-foreground/20"
        strokeDasharray="3 4"
      />
      <path d={`M${x} 0V${H}`} className="stroke-foreground/60" />
      <path ref={line} fill="none" stroke={color} strokeWidth={2} />
    </svg>
  )
}

/** Recent level going in (grey) and coming out, against the target. */
function LevelView({ values, channel, color }: ViewProps) {
  const before = useRef<SVGPathElement>(null)
  const after = useRef<SVGPathElement>(null)
  const state = useRef({
    gain: 0,
    wait: 0,
    a: Array<number>(80).fill(-60),
    b: Array<number>(80).fill(-60),
  })
  useFrame((t, dt) => {
    const s = state.current
    s.wait += dt
    if (s.wait < 1 / 30) return
    const level = effectInput("level", channel, t)
    const want =
      level < -45 ? s.gain : clamp(values.target - level, -24, values.boost)
    s.gain =
      effectGain("level") ??
      s.gain + (want - s.gain) * Math.min(1, (s.wait * 1000) / values.speed)
    s.wait = 0
    s.a = [...s.a.slice(1), level]
    s.b = [...s.b.slice(1), level + s.gain]
    before.current?.setAttribute(
      "d",
      path(79, (x) => py(s.a[Math.round(x * 79)]))
    )
    after.current?.setAttribute(
      "d",
      path(79, (x) => py(s.b[Math.round(x * 79)]))
    )
  })
  return (
    <svg {...svgProps} fill="none">
      <path
        d={`M0 ${py(values.target)}H${W}`}
        className="stroke-foreground/60"
      />
      <path ref={before} className="stroke-foreground/30" strokeWidth={1.5} />
      <path ref={after} stroke={color} strokeWidth={2} />
    </svg>
  )
}

function ReverbView({ values, color }: ViewProps) {
  const { size, decay, mix } = values
  const gap = 0.01 + (size / 100) * 0.05
  let d = ""
  for (let t = gap; t < 2; t += 0.035) {
    const h = Math.pow(10, (-3 * t) / decay) * (mix / 100) * H * 0.9
    if (h > 0.5) d += `M${((t / 2) * W).toFixed(1)} ${H}V${(H - h).toFixed(1)}`
  }
  return (
    <svg {...svgProps}>
      <path
        d={`M2 ${H}V${H * 0.1}`}
        className="stroke-foreground/60"
        strokeWidth={2}
      />
      <path d={d} stroke={color} strokeWidth={2} />
    </svg>
  )
}

function PitchView({ values, color }: ViewProps) {
  const wave = (ratio: number) =>
    path(120, (x) => H / 2 - Math.sin(x * Math.PI * 6 * ratio) * H * 0.32)
  return (
    <svg {...svgProps} fill="none">
      <path d={wave(1)} className="stroke-foreground/25" strokeWidth={1.5} />
      <path
        d={wave(Math.pow(2, values.pitch / 12))}
        stroke={color}
        strokeWidth={2}
      />
    </svg>
  )
}

const VIEWS: Partial<Record<PluginType, React.ComponentType<ViewProps>>> = {
  denoise: NoiseView,
  deess: DeessView,
  level: LevelView,
  reverb: ReverbView,
  pitch: PitchView,
}

/** Picture on top, knobs underneath. Everything except the EQ uses this. */
export function PluginView({
  type,
  values: saved,
  channel,
  onChange,
}: {
  type: PluginType
  values: Values
  channel: ChannelId
  onChange: (v: Values) => void
}) {
  const { params, curve, handle } = PLUGINS[type]
  // Settings saved before a knob existed don't have it.
  const values: Values = {
    ...Object.fromEntries(params.map((x) => [x.key, x.initial])),
    ...saved,
  }
  const color = channelColor(channel)
  const View = VIEWS[type]
  const grip = params.find((x) => x.key === handle)
  const view = { type, values, channel, color }

  return (
    <div className="flex min-h-0 min-w-0 flex-1 flex-col gap-2">
      <div className="relative min-h-0 flex-1 overflow-hidden rounded-md bg-well">
        {View && <View {...view} />}
        {curve && (
          <CurveView
            {...view}
            curve={curve}
            handleAt={grip && values[grip.key]}
            onHandle={
              grip &&
              ((v) =>
                onChange({
                  ...values,
                  [grip.key]: Math.round(clamp(v, grip.min, grip.max)),
                }))
            }
          />
        )}
      </div>
      <div
        className={cn(
          "grid shrink-0 justify-items-center gap-y-1.5",
          params.length === 2 && "grid-cols-2",
          params.length > 2 && "grid-cols-3",
          params.length > 6 && "grid-cols-4"
        )}
      >
        {params.map((x) => (
          <Knob
            key={x.key}
            label={x.label}
            value={values[x.key]}
            min={x.min}
            max={x.max}
            step={x.step}
            log={x.log}
            center={x.center}
            reset={x.initial}
            color={color}
            fmt={x.fmt}
            onChange={(v) => onChange({ ...values, [x.key]: v })}
          />
        ))}
      </div>
    </div>
  )
}
