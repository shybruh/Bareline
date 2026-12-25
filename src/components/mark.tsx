/** How long the bars are, and their colours. */
const BARS = [
  [9, "currentColor"],
  [11, "var(--ch-game)"],
  [7, "var(--ch-chat)"],
  [12, "var(--ch-media)"],
  [10, "currentColor"],
] as const

/** The logo. Sharpest at multiples of 16 pixels. */
export function Mark({ className }: { className?: string }) {
  return (
    <svg viewBox="0 0 16 16" className={className} aria-hidden>
      {BARS.map(([width, fill], i) => (
        <rect
          key={i}
          x={2}
          y={1 + i * 3}
          width={width}
          height={2}
          rx={1}
          fill={fill}
        />
      ))}
    </svg>
  )
}
