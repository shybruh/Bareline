import { useEffect, useRef, useState } from "react"
import type { Clip } from "@/lib/mock"
import { moments, usePreviews } from "@/lib/previews"
import { cn } from "@/lib/utils"

/** A picture of the clip. With `playing` it goes through a few of them, or
 * stays at the one closest to `at`. */
export function Scene({
  clip,
  className,
  playing = false,
  at = null,
}: {
  clip: Clip
  className?: string
  playing?: boolean
  at?: number | null
}) {
  if (!clip.src) return <Drawing clip={clip} className={className} />
  return <Stills clip={clip} className={className} playing={playing} at={at} />
}

/** How long each picture stays. */
const STAY = 1000

function Stills({
  clip,
  className,
  playing,
  at,
}: {
  clip: Clip
  className?: string
  playing: boolean
  at: number | null
}) {
  const box = useRef<HTMLDivElement>(null)
  const [near, setNear] = useState(false)
  useEffect(() => {
    const seen = new IntersectionObserver(
      ([e]) => setNear(e.isIntersecting),
      // What scrolls is further up, and its edges would cut the margin off.
      { root: box.current!.closest("[data-scroll]"), rootMargin: "600px" }
    )
    seen.observe(box.current!)
    return () => seen.disconnect()
  }, [])
  const pictures = usePreviews(clip, near, playing)
  const cover = moments(clip)[0]
  const ready = [...pictures.keys()].sort((a, b) => a - b)

  const [step, setStep] = useState(0)
  const moving = playing && at === null && ready.length > 1
  useEffect(() => {
    if (!moving) return
    const timer = setInterval(() => setStep((n) => n + 1), STAY)
    return () => {
      clearInterval(timer)
      setStep(0)
    }
  }, [moving])

  let t = cover
  if (at !== null)
    for (const p of ready) t = Math.abs(p - at) < Math.abs(t - at) ? p : t
  else if (moving) t = ready[(ready.indexOf(cover) + step) % ready.length]

  return (
    <div ref={box} className={cn("relative", className)}>
      {near &&
        ready.map((p) => (
          <img
            key={p}
            src={pictures.get(p)}
            alt=""
            draggable={false}
            className={cn(
              "absolute inset-0 h-full w-full animate-in object-cover transition-opacity duration-300 fade-in",
              // The cover stays below, so nothing shines through a change.
              p === cover ? "opacity-100" : "z-1",
              p !== cover && p !== t && "opacity-0"
            )}
          />
        ))}
    </div>
  )
}

/** Stands in for video in a plain browser. */
function Drawing({ clip, className }: { clip: Clip; className?: string }) {
  const h = clip.hue
  const r = (i: number) => {
    const v = Math.sin((clip.id.charCodeAt(0) + 1) * 97.3 + i * 41.7) * 1e4
    return v - Math.floor(v)
  }
  const block = (i: number, x: number, w: number, top: number, l: number) => (
    <rect
      key={i}
      x={x}
      y={top}
      width={w}
      height={90 - top}
      fill={`oklch(${l} 0.035 ${h})`}
    />
  )
  return (
    <svg
      viewBox="0 0 160 90"
      preserveAspectRatio="xMidYMid slice"
      className={className}
      aria-hidden
    >
      <rect width="160" height="90" fill={`oklch(0.66 0.05 ${h})`} />
      <rect width="160" height="30" fill={`oklch(0.72 0.045 ${h})`} />
      {[0, 1, 2, 3, 4].map((i) =>
        block(
          i,
          i * 34 - r(i) * 12,
          24 + r(i + 5) * 16,
          22 + r(i + 9) * 16,
          0.52
        )
      )}
      <path
        d="M0 90 L0 60 L58 50 L104 50 L160 62 L160 90Z"
        fill={`oklch(0.46 0.04 ${h})`}
      />
      <path
        d={`M0 90 L0 ${8 + r(20) * 12} L${26 + r(21) * 16} ${22 + r(22) * 8} L${26 + r(21) * 16} 62 Z`}
        fill={`oklch(0.36 0.035 ${h})`}
      />
      <path
        d={`M160 90 L160 ${4 + r(23) * 14} L${124 + r(24) * 12} ${24 + r(25) * 8} L${124 + r(24) * 12} 64 Z`}
        fill={`oklch(0.3 0.03 ${h})`}
      />
      <path d="M100 90 L112 72 L122 70 L138 90Z" fill="oklch(0.2 0.01 250)" />
      <g stroke="oklch(0.95 0.02 150)" strokeWidth="0.6">
        <path d="M80 41.5V44M80 46V48.5M76.5 45H79M81 45H83.5" />
      </g>
    </svg>
  )
}
