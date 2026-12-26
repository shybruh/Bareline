import { useEffect, useMemo, useRef, useState } from "react"
import { Plus, RefreshCw } from "lucide-react"
import { Popover } from "radix-ui"
import { findVsts, onVsts, type FoundVst } from "@/lib/audio"
import { PLUGINS, type PluginType } from "@/lib/plugins"
import { cn } from "@/lib/utils"

type Choice = { id: string; name: string; tag?: string; pick: () => void }

/** Built-in effects first, then installed plugins, with a search box. */
export function AddEffect({
  missing,
  vsts,
  wide,
  onAdd,
  onAddVst,
}: {
  missing: PluginType[]
  /** False when the channel has no room for more plugins. */
  vsts: boolean
  wide: boolean
  onAdd: (type: PluginType) => void
  onAddVst: (vst: FoundVst) => void
}) {
  const [open, setOpen] = useState(false)
  const [query, setQuery] = useState("")
  const [at, setAt] = useState(0)
  const [found, setFound] = useState<FoundVst[] | null>(null)
  const list = useRef<HTMLDivElement>(null)

  useEffect(() => onVsts(setFound), [])

  const look = (again = false) => {
    if (again) setFound(null)
    void findVsts(again)
      .catch(() => [])
      .then(setFound)
  }

  const [own, theirs] = useMemo(() => {
    const words = query.toLowerCase().split(/\s+/)
    const hit = (x: Choice) =>
      words.every((word) => x.name.toLowerCase().includes(word))
    return [
      missing
        .map((t): Choice => ({
          id: t,
          name: PLUGINS[t].name,
          pick: () => onAdd(t),
        }))
        .filter(hit),
      (vsts ? (found ?? []) : [])
        .map((v): Choice => ({
          id: v.path,
          name: v.name,
          tag: `VST${v.format}`,
          pick: () => onAddVst(v),
        }))
        .filter(hit),
    ]
  }, [query, missing, vsts, found, onAdd, onAddVst])
  const all = [...own, ...theirs]
  const active = Math.min(at, all.length - 1)

  const choose = (x: Choice | undefined) => {
    if (!x) return
    x.pick()
    setOpen(false)
  }
  const move = (to: number) => {
    const next = Math.max(0, Math.min(all.length - 1, to))
    setAt(next)
    list.current
      ?.querySelector(`[data-i="${next}"]`)
      ?.scrollIntoView({ block: "nearest" })
  }

  const row = (x: Choice, i: number) => (
    <div
      key={x.id}
      id={`effect-${i}`}
      data-i={i}
      role="option"
      aria-selected={i === active}
      onPointerMove={() => setAt(i)}
      onClick={() => choose(x)}
      className={cn(
        "flex h-7 cursor-default items-center gap-2 rounded-md px-2 text-xs",
        i === active && "bg-accent text-accent-foreground"
      )}
    >
      <span className="mr-auto truncate">{x.name}</span>
      {x.tag && (
        <span className="text-[0.625rem] text-muted-foreground">{x.tag}</span>
      )}
    </div>
  )

  return (
    <Popover.Root
      open={open}
      onOpenChange={(next) => {
        setOpen(next)
        if (next) {
          setQuery("")
          setAt(0)
          look()
        }
      }}
    >
      <Popover.Trigger
        aria-label="Add effect"
        title="Add effect"
        className={cn(
          "grid min-w-8 shrink-0 place-items-center rounded-lg border border-dashed text-muted-foreground outline-none hover:bg-card hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring",
          wide && "flex-1"
        )}
      >
        <Plus className="size-4" />
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Content
          align="end"
          side="top"
          sideOffset={6}
          collisionPadding={8}
          className="z-50 flex max-h-[min(26rem,var(--radix-popover-content-available-height))] w-64 flex-col rounded-lg border bg-popover text-popover-foreground shadow-lg"
        >
          <div className="flex shrink-0 items-center border-b">
            <input
              autoFocus
              value={query}
              placeholder="Search"
              aria-label="Search effects"
              role="combobox"
              aria-expanded
              aria-controls="effects"
              aria-activedescendant={`effect-${active}`}
              onChange={(e) => {
                setQuery(e.target.value)
                setAt(0)
              }}
              onKeyDown={(e) => {
                if (e.key === "ArrowDown") move(active + 1)
                else if (e.key === "ArrowUp") move(active - 1)
                else if (e.key === "Enter") choose(all[active])
                else return
                e.preventDefault()
              }}
              className="h-9 min-w-0 flex-1 bg-transparent px-3 text-xs outline-none placeholder:text-muted-foreground"
            />
            <button
              type="button"
              aria-label="Look for new plugins"
              title="Look for new plugins"
              onClick={() => look(true)}
              className="mr-1.5 grid size-6 place-items-center rounded-md text-muted-foreground outline-none hover:bg-accent hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring"
            >
              <RefreshCw
                className={cn("size-3", found === null && "animate-spin")}
              />
            </button>
          </div>
          <div
            ref={list}
            id="effects"
            role="listbox"
            aria-label="Effects"
            className="min-h-0 overflow-y-auto p-1"
          >
            {own.map(row)}
            {own.length > 0 && theirs.length > 0 && (
              <div className="mx-1 my-1 h-px bg-border" />
            )}
            {theirs.map((x, i) => row(x, own.length + i))}
            {all.length === 0 && found !== null && (
              <p className="p-2 text-xs text-muted-foreground">Nothing found</p>
            )}
          </div>
        </Popover.Content>
      </Popover.Portal>
    </Popover.Root>
  )
}
