import { useRef } from "react"
import { Slider } from "radix-ui"
import { clamp } from "@/lib/dsp"
import { useFrame } from "@/lib/live"
import { cn } from "@/lib/utils"

const TICKS = [100, 75, 50, 25, 0]

/** Stereo meter with a triangle handle. `level` is the live signal, 0 to 1. */
export function Fader({
  label,
  value,
  color,
  dim,
  level,
  onChange,
}: {
  label: string
  value: number
  color: string
  dim?: boolean
  level: (t: number, side: number) => number
  onChange: (v: number) => void
}) {
  const bars = useRef<(HTMLDivElement | null)[]>([])
  const peak = useRef([0, 0])

  useFrame((t, dt) => {
    bars.current.forEach((el, i) => {
      const target = level(t, i)
      // Fast up, slow down, like a real peak meter.
      peak.current[i] = Math.max(target, peak.current[i] - dt * 0.9)
      if (el) el.style.transform = `scaleY(${peak.current[i]})`
    })
  })

  return (
    <Slider.Root
      orientation="vertical"
      value={[value]}
      onValueChange={([v]) => onChange(v)}
      onWheel={(e) => onChange(clamp(value + (e.deltaY < 0 ? 2 : -2), 0, 100))}
      className={cn(
        "relative flex min-h-20 w-14 flex-1 touch-none",
        dim && "opacity-40"
      )}
    >
      <Slider.Track className="relative my-1.5 flex h-[calc(100%-0.75rem)] w-3.5 gap-0.5">
        {[0, 1].map((i) => (
          <div
            key={i}
            className="relative flex-1 overflow-hidden rounded-[2px] bg-well"
          >
            <div
              ref={(el) => {
                bars.current[i] = el
              }}
              className="absolute inset-0 origin-bottom"
              style={{ background: color, transform: "scaleY(0)" }}
            />
          </div>
        ))}
      </Slider.Track>
      <div
        className="pointer-events-none absolute inset-y-1.5 left-7 w-7 text-[0.625rem] text-muted-foreground tabular-nums"
        aria-hidden
      >
        {TICKS.map((v) => (
          <span
            key={v}
            className="absolute -translate-y-1/2"
            style={{ top: `${100 - v}%` }}
          >
            {v}
          </span>
        ))}
      </div>
      <Slider.Thumb
        aria-label={`${label} volume`}
        className="group block h-3 w-6.5 cursor-ns-resize outline-none"
      >
        <svg
          viewBox="0 0 26 12"
          className="block h-3 w-6.5 overflow-visible"
          aria-hidden
        >
          <path d="M0 6H16" className="stroke-foreground" strokeWidth={1.5} />
          <path
            d="M15 6L25 0.5V11.5Z"
            className="fill-foreground stroke-ring group-focus-visible:stroke-3"
          />
        </svg>
      </Slider.Thumb>
    </Slider.Root>
  )
}
