import { useRef, useState } from "react"
import { clamp } from "@/lib/dsp"

// Height of the effects. The mixer takes whatever is left.
// In sixteenths of a rem, so that they grow with the layout.
const START = 336
const MIN = 290
const MAX = 420
const MIN_TOP = 176

const pixels = () =>
  parseFloat(getComputedStyle(document.documentElement).fontSize) / 16

/** Two stacked panes with a draggable divider. Double-click resets it. */
export function Split({
  top,
  bottom,
}: {
  top: React.ReactNode
  bottom: React.ReactNode
}) {
  const box = useRef<HTMLDivElement>(null)
  const [height, setHeight] = useState(START)
  const set = (h: number) =>
    setHeight(
      clamp(
        h,
        MIN,
        Math.max(
          MIN,
          Math.min(MAX, box.current!.clientHeight / pixels() - MIN_TOP)
        )
      )
    )

  return (
    <div ref={box} className="flex h-full flex-col">
      <div className="flex min-h-0 flex-1">{top}</div>
      <div
        role="separator"
        aria-label="Resize effects"
        aria-orientation="horizontal"
        aria-valuenow={height}
        tabIndex={0}
        className="group relative z-10 h-px shrink-0 cursor-row-resize touch-none bg-border outline-none after:absolute after:inset-x-0 after:-inset-y-1.5 hover:bg-foreground/60 focus-visible:bg-foreground"
        onPointerDown={(e) => e.currentTarget.setPointerCapture(e.pointerId)}
        onPointerMove={(e) => {
          if (e.currentTarget.hasPointerCapture(e.pointerId))
            set(
              (box.current!.getBoundingClientRect().bottom - e.clientY) /
                pixels()
            )
        }}
        onDoubleClick={() => setHeight(START)}
        onKeyDown={(e) => {
          if (e.key === "ArrowUp") set(height + 16)
          if (e.key === "ArrowDown") set(height - 16)
        }}
      />
      <div className="flex shrink-0" style={{ height: `${height / 16}rem` }}>
        {bottom}
      </div>
    </div>
  )
}
