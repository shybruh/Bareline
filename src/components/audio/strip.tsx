import { useState } from "react"
import { Plus, ScreenShareOff } from "lucide-react"
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuTrigger,
} from "@/components/ui/context-menu"
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu"
import type { AppEntry, ChannelId } from "@/lib/mock"
import { cn } from "@/lib/utils"

/** One mixer column: title, content on the left, fader on the right. */
export function Strip({
  name,
  color,
  selected,
  replaced,
  onSelect,
  onDropApp,
  fader,
  children,
}: {
  name: string
  color?: string
  selected?: boolean
  /** Streaming one of its apps gives no sound. */
  replaced?: boolean
  onSelect?: () => void
  onDropApp?: (id: string) => void
  fader: React.ReactNode
  children: React.ReactNode
}) {
  const [over, setOver] = useState(false)
  const title = "h-6 shrink-0 px-2 text-left text-xs font-semibold"
  return (
    <section
      aria-label={name}
      onPointerDown={onSelect}
      onFocusCapture={onSelect}
      onDragEnter={(e) => {
        if (!onDropApp) return
        e.preventDefault()
        setOver(true)
      }}
      onDragOver={(e) => onDropApp && e.preventDefault()}
      onDragLeave={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node)) setOver(false)
      }}
      onDrop={(e) => {
        setOver(false)
        onDropApp?.(e.dataTransfer.getData("text/plain"))
      }}
      className={cn(
        "flex min-w-0 flex-1 flex-col border-r last:border-r-0",
        (selected || over) && "bg-card"
      )}
    >
      {onSelect ? (
        <button
          type="button"
          aria-pressed={selected}
          onClick={onSelect}
          className={cn(
            title,
            "flex items-center justify-between text-black outline-none focus-visible:ring-2 focus-visible:ring-foreground focus-visible:ring-inset"
          )}
          style={{ background: color }}
        >
          {name}
          {replaced && (
            <span title="Streaming these apps on Discord has no sound while this channel has effects or its own output">
              <ScreenShareOff
                className="size-3.5"
                aria-label="No sound in Discord streams"
              />
            </span>
          )}
        </button>
      ) : (
        <div className={cn(title, "bg-secondary leading-6")}>{name}</div>
      )}
      <div className="flex min-h-0 flex-1 gap-3 p-2">
        <div className="flex min-w-0 flex-1 flex-col gap-2">{children}</div>
        <div className="flex w-14 shrink-0 flex-col gap-1.5">{fader}</div>
      </div>
    </section>
  )
}

export function AppSlots({
  apps,
  others,
  targets,
  onMove,
  channel,
}: {
  apps: AppEntry[]
  others: AppEntry[]
  targets: { id: ChannelId; name: string }[]
  onMove: (app: string, to: ChannelId | null) => void
  channel: ChannelId
}) {
  return (
    <div className="flex min-h-0 flex-1 flex-col gap-0.5 overflow-y-auto">
      {apps.map((a) => (
        <ContextMenu key={a.id}>
          <ContextMenuTrigger asChild>
            <div
              tabIndex={0}
              draggable
              title={a.name}
              onDragStart={(e) => e.dataTransfer.setData("text/plain", a.id)}
              className="flex h-6 shrink-0 cursor-grab items-center gap-1.5 rounded-sm bg-secondary px-1.5 text-xs outline-none hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset active:cursor-grabbing"
            >
              <span
                className={cn("truncate", !a.live && "text-muted-foreground")}
              >
                {a.name}
              </span>
            </div>
          </ContextMenuTrigger>
          <ContextMenuContent>
            {targets.map((t) => (
              <ContextMenuItem
                key={t.id}
                className="text-xs"
                onSelect={() => onMove(a.id, t.id)}
              >
                Move to {t.name}
              </ContextMenuItem>
            ))}
            <ContextMenuItem
              className="text-xs"
              onSelect={() => onMove(a.id, null)}
            >
              Remove
            </ContextMenuItem>
          </ContextMenuContent>
        </ContextMenu>
      ))}
      <DropdownMenu>
        <DropdownMenuTrigger
          aria-label="Add app"
          className="flex h-6 shrink-0 items-center rounded-sm bg-muted/40 px-1.5 text-muted-foreground outline-none hover:bg-muted hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset"
        >
          <Plus className="size-3" />
        </DropdownMenuTrigger>
        <DropdownMenuContent className="min-w-40">
          {others.length === 0 && (
            <DropdownMenuItem disabled className="text-xs">
              No apps playing sound
            </DropdownMenuItem>
          )}
          {others.map((a) => (
            <DropdownMenuItem
              key={a.id}
              className="text-xs"
              onSelect={() => onMove(a.id, channel)}
            >
              {a.name}
            </DropdownMenuItem>
          ))}
        </DropdownMenuContent>
      </DropdownMenu>
    </div>
  )
}

/** Small square on/off button under a fader. */
export function MiniToggle({
  label,
  on,
  color,
  onClick,
  children,
}: {
  label: string
  on: boolean
  color: string
  onClick: () => void
  children: React.ReactNode
}) {
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      aria-pressed={on}
      onClick={onClick}
      className={cn(
        "grid h-6 flex-1 place-items-center rounded-sm text-xs font-semibold outline-none focus-visible:ring-2 focus-visible:ring-ring [&_svg]:size-3.5",
        on
          ? "text-black"
          : "bg-secondary text-muted-foreground hover:text-foreground"
      )}
      style={on ? { background: color } : undefined}
    >
      {children}
    </button>
  )
}
