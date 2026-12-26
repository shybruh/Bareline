import { useRef, useState } from "react"
import { clamp } from "@/lib/dsp"
import { cn } from "@/lib/utils"

const R = 13
const point = (n: number, r: number) => {
  const a = ((n * 270 - 225) * Math.PI) / 180
  return `${(16 + r * Math.cos(a)).toFixed(2)} ${(16 + r * Math.sin(a)).toFixed(2)}`
}
const arc = (from: number, to: number) => {
  const [a, b] = from < to ? [from, to] : [to, from]
  return `M${point(a, R)}A${R} ${R} 0 ${(b - a) * 270 > 180 ? 1 : 0} 1 ${point(b, R)}`
}

/** Drag up or down, scroll, use the arrows, or click the number to type. */
export function Knob({
  label,
  value,
  min,
  max,
  step = 0.1,
  log,
  center,
  reset,
  color,
  disabled,
  fmt,
  onChange,
}: {
  label: string
  value: number
  min: number
  max: number
  step?: number
  log?: boolean
  /** Draw the arc from this value instead of from the minimum. */
  center?: number
  reset?: number
  color: string
  disabled?: boolean
  fmt: (v: number) => string
  onChange: (v: number) => void
}) {
  const drag = useRef<{ y: number; n: number } | null>(null)
  const [draft, setDraft] = useState<string | null>(null)

  const norm = (v: number) =>
    log ? Math.log(v / min) / Math.log(max / min) : (v - min) / (max - min)
  const set = (n: number) => {
    const c = clamp(n, 0, 1)
    const v = log ? min * Math.pow(max / min, c) : min + c * (max - min)
    onChange(clamp(Math.round(v / step) * step, min, max))
  }
  const n = norm(value)
  const nudge = (d: number) => {
    if (log) set(n + d * 0.01)
    else
      onChange(
        clamp(
          Math.round((value + d * Math.max(step, (max - min) / 100)) / step) *
            step,
          min,
          max
        )
      )
  }

  const commit = () => {
    const v = parseFloat(draft ?? "")
    if (Number.isFinite(v)) onChange(clamp(v, min, max))
    setDraft(null)
  }

  return (
    <div
      className={cn(
        "flex w-16 flex-col items-center text-[0.6875rem] leading-4",
        disabled && "pointer-events-none opacity-35"
      )}
    >
      <span className="text-muted-foreground">{label}</span>
      <div
        role="slider"
        tabIndex={disabled ? -1 : 0}
        aria-label={label}
        aria-disabled={disabled}
        aria-valuemin={min}
        aria-valuemax={max}
        aria-valuenow={value}
        aria-valuetext={fmt(value)}
        className="size-8 cursor-ns-resize touch-none rounded-full outline-none focus-visible:ring-2 focus-visible:ring-ring"
        onPointerDown={(e) => {
          e.currentTarget.setPointerCapture(e.pointerId)
          drag.current = { y: e.clientY, n }
        }}
        onPointerMove={(e) => {
          if (!drag.current) return
          const next = clamp(
            drag.current.n +
              (drag.current.y - e.clientY) / (e.shiftKey ? 900 : 160),
            0,
            1
          )
          drag.current = { y: e.clientY, n: next }
          set(next)
        }}
        onPointerUp={() => (drag.current = null)}
        onPointerCancel={() => (drag.current = null)}
        onDoubleClick={() => reset !== undefined && onChange(reset)}
        onWheel={(e) => nudge(e.deltaY < 0 ? 2 : -2)}
        onKeyDown={(e) => {
          const d = {
            ArrowUp: 1,
            ArrowRight: 1,
            ArrowDown: -1,
            ArrowLeft: -1,
            PageUp: 10,
            PageDown: -10,
          }[e.key]
          if (!d) return
          e.preventDefault()
          nudge(d)
        }}
      >
        <svg viewBox="0 0 32 32" fill="none" strokeWidth={2.5} aria-hidden>
          <path d={arc(0, 1)} className="stroke-foreground/20" />
          <path
            d={arc(center === undefined ? 0 : norm(center), n)}
            stroke={color}
          />
          <path
            d={`M16 16L${point(n, R)}`}
            className="stroke-foreground"
            strokeWidth={2}
          />
        </svg>
      </div>
      {draft === null ? (
        <button
          type="button"
          aria-label={`Type ${label}`}
          disabled={disabled}
          onClick={() => setDraft(String(+value.toFixed(2)))}
          className="rounded-sm px-1 tabular-nums outline-none hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring"
        >
          {fmt(value)}
        </button>
      ) : (
        <input
          autoFocus
          aria-label={label}
          inputMode="decimal"
          value={draft}
          onFocus={(e) => e.target.select()}
          onChange={(e) => setDraft(e.target.value)}
          onBlur={commit}
          onKeyDown={(e) => {
            if (e.key === "Enter") commit()
            if (e.key === "Escape") setDraft(null)
          }}
          className="h-4 w-14 rounded-sm bg-well text-center tabular-nums ring-1 ring-ring outline-none"
        />
      )}
    </div>
  )
}
