import { X } from "lucide-react"
import { cn } from "@/lib/utils"

/** One effect in the strip: a title bar with a power dot, then its controls. */
export function Device({
  name,
  on,
  color,
  onToggle,
  onRemove,
  extra,
  className,
  children,
  drag,
  onNudge,
}: {
  name: string
  on: boolean
  color: string
  onToggle: (on: boolean) => void
  onRemove: () => void
  extra?: React.ReactNode
  className?: string
  children: React.ReactNode
  drag?: {
    active: boolean
    onStart: () => void
    onEnter: () => void
    onEnd: () => void
  }
  onNudge?: (d: -1 | 1) => void
}) {
  return (
    <section
      aria-label={name}
      onDragEnter={drag?.onEnter}
      onDragOver={(e) => drag && e.preventDefault()}
      className={cn(
        "flex min-h-0 flex-col overflow-hidden rounded-lg border bg-card",
        drag?.active && "opacity-50",
        className
      )}
    >
      <header
        draggable={!!drag}
        onDragStart={drag?.onStart}
        onDragEnd={drag?.onEnd}
        className={cn(
          "flex h-8 shrink-0 items-center gap-2 bg-secondary px-2",
          drag && "cursor-grab"
        )}
      >
        <button
          type="button"
          role="switch"
          aria-checked={on}
          aria-label={name}
          onClick={() => onToggle(!on)}
          onKeyDown={(e) => {
            if (!e.altKey) return
            if (e.key === "ArrowLeft") onNudge?.(-1)
            if (e.key === "ArrowRight") onNudge?.(1)
          }}
          className="grid size-5 shrink-0 place-items-center rounded-full outline-none focus-visible:ring-2 focus-visible:ring-ring"
        >
          <span
            className="size-3 rounded-full border-[1.5px] border-muted-foreground"
            style={on ? { background: color, borderColor: color } : undefined}
          />
        </button>
        <h2
          className={cn(
            "mr-auto truncate text-xs font-semibold",
            !on && "text-muted-foreground"
          )}
        >
          {name}
        </h2>
        {extra}
        <button
          type="button"
          aria-label={`Remove ${name}`}
          title="Remove"
          onClick={onRemove}
          className="-mr-1 grid size-5 shrink-0 place-items-center rounded-sm text-muted-foreground outline-none hover:bg-muted hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring"
        >
          <X className="size-3" />
        </button>
      </header>
      <div
        className={cn(
          "flex min-h-0 flex-1 p-2 transition-opacity",
          !on && "opacity-45"
        )}
      >
        {children}
      </div>
    </section>
  )
}
