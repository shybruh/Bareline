import { useCallback, useEffect, useRef, useState } from "react"
import type { Clip } from "@/lib/mock"

/** A picture of the clip. */
export function Scene({ clip, className }: { clip: Clip; className?: string }) {
  if (!clip.src) return <Drawing clip={clip} className={className} />
  return <Still clip={clip} className={className} />
}

/** One picture of the video. Only a few dozen videos can be open at a time, so
 * those far off screen aren't. */
function Still({ clip, className }: { clip: Clip; className?: string }) {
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
  // The start is often a menu or a loading screen.
  const at = clip.kills.length
    ? Math.max(0, clip.kills[0] - 0.2)
    : Math.min(clip.length / 4, 60)
  const src = `${clip.src}#t=${at.toFixed(1)}`
  // A removed video would keep loading until it is cleaned up. Set here, as it
  // is also let go, and wanted again, when the user goes to another page.
  const load = useCallback(
    (v: HTMLVideoElement) => {
      v.src = src
      return () => {
        v.removeAttribute("src")
        v.load()
      }
    },
    [src]
  )
  return (
    <div ref={box} className={className}>
      {near && (
        <video
          ref={load}
          preload="metadata"
          muted
          tabIndex={-1}
          className="h-full w-full object-cover"
        />
      )}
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
