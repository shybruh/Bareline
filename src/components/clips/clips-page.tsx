import { useEffect, useRef, useState } from "react"
import {
  Check,
  Crosshair,
  FolderOpen,
  Pencil,
  Search,
  Star,
  Trash2,
  X,
} from "lucide-react"
import { Button } from "@/components/ui/button"
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuTrigger,
} from "@/components/ui/context-menu"
import { Input } from "@/components/ui/input"
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select"
import { dragOut } from "@/lib/clips"
import { fmtSize, fmtTime, type Clip } from "@/lib/mock"
import { cn } from "@/lib/utils"
import { ClipEditor, type ExportClip } from "./clip-editor"
import { Scene } from "./scene"

function ClipCard({
  clip,
  selected,
  selecting,
  onOpen,
  onSelect,
  onRename,
  onFavorite,
  onDelete,
  deletes,
  onShow,
}: {
  clip: Clip
  selected: boolean
  /** Some clip is selected, so a click selects too. */
  selecting: boolean
  onOpen: (e: React.MouseEvent) => void
  onSelect: (e: React.MouseEvent) => void
  onRename: (title: string) => void
  onFavorite: () => void
  onDelete: () => void
  /** How many clips Delete takes. */
  deletes: number
  onShow: () => void
}) {
  const [naming, setNaming] = useState(false)
  const wantsName = useRef(false)
  /** Removing the field makes it lose focus, which must not save again. */
  const ended = useRef(false)
  const startNaming = () => {
    ended.current = false
    setNaming(true)
  }
  const endNaming = (name?: string) => {
    if (ended.current) return
    ended.current = true
    setNaming(false)
    const title = name?.trim()
    if (title && title !== clip.title) onRename(title)
  }

  return (
    <ContextMenu>
      <ContextMenuTrigger asChild>
        <div className="group relative flex flex-col gap-2.5">
          {/* Covers the card, so other controls can lie on top. */}
          <button
            type="button"
            data-clip={clip.id}
            aria-label={clip.title}
            onClick={onOpen}
            onKeyDown={(e) => e.key === "F2" && startNaming()}
            {...dragOut(clip.path)}
            className="absolute inset-0 z-10 rounded-lg outline-none focus-visible:ring-3 focus-visible:ring-ring/50 focus-visible:ring-offset-4 focus-visible:ring-offset-background"
          />
          <button
            type="button"
            role="checkbox"
            aria-checked={selected}
            aria-label={`Select ${clip.title}`}
            onClick={onSelect}
            className={cn(
              "absolute top-0 left-0 z-20 grid size-10 place-items-center rounded-lg opacity-0 outline-none group-hover:opacity-100 focus-visible:opacity-100 focus-visible:ring-3 focus-visible:ring-ring/50",
              selecting && "opacity-100"
            )}
          >
            <span
              className={cn(
                "grid size-5 place-items-center rounded-sm border-2 border-white bg-black/45 text-black",
                selected && "bg-white"
              )}
            >
              {selected && <Check className="size-3.5" strokeWidth={3} />}
            </span>
          </button>
          <button
            type="button"
            aria-pressed={!!clip.favorite}
            aria-label={`Favorite ${clip.title}`}
            onClick={onFavorite}
            className={cn(
              "absolute top-0 right-0 z-20 grid size-10 place-items-center rounded-lg text-white opacity-0 outline-none group-hover:opacity-100 focus-visible:opacity-100 focus-visible:ring-3 focus-visible:ring-ring/50",
              clip.favorite && "opacity-100"
            )}
          >
            <span className="grid size-6 place-items-center rounded-sm bg-black/45">
              <Star className={cn("size-4", clip.favorite && "fill-current")} />
            </span>
          </button>
          <div
            className={cn(
              "relative aspect-video w-full overflow-hidden rounded-lg bg-muted",
              selected &&
                "ring-2 ring-foreground ring-offset-2 ring-offset-background"
            )}
          >
            <Scene
              clip={clip}
              className="block h-full w-full transition-transform duration-200 group-hover:scale-[1.03]"
            />
            <div className="absolute inset-x-0 bottom-0 h-14 bg-linear-to-t from-black/70 to-transparent" />
            <span className="absolute right-3 bottom-5 text-xs font-medium text-white tabular-nums">
              {fmtTime(clip.length)}
            </span>
            {/* Where the kills are, at a glance. */}
            <div className="absolute inset-x-3 bottom-3 h-px bg-white/45">
              {clip.kills.map((k) => (
                <span
                  key={k}
                  className="absolute -top-1 h-[9px] w-0.5 rounded-full bg-white"
                  style={{ left: `${(k / clip.length) * 100}%` }}
                />
              ))}
            </div>
          </div>
          <div className="flex h-5 w-full items-center justify-between gap-3">
            {naming ? (
              <input
                aria-label="Clip name"
                defaultValue={clip.title}
                autoFocus
                onFocus={(e) => e.currentTarget.select()}
                onKeyDown={(e) => {
                  if (e.key === "Escape") endNaming()
                  if (e.key === "Enter") endNaming(e.currentTarget.value)
                }}
                onBlur={(e) => endNaming(e.currentTarget.value)}
                className="z-20 -ml-1.5 h-6 min-w-0 flex-1 rounded-sm bg-muted px-1.5 text-sm font-medium ring-2 ring-ring/50 outline-none"
              />
            ) : (
              <span className="flex min-w-0 items-center gap-1">
                <span className="truncate text-sm font-medium">
                  {clip.title}
                </span>
                <button
                  type="button"
                  aria-label={`Rename ${clip.title}`}
                  onClick={startNaming}
                  className="z-20 grid size-6 shrink-0 place-items-center rounded-sm text-muted-foreground opacity-0 outline-none group-hover:opacity-100 hover:bg-muted hover:text-foreground focus-visible:opacity-100 focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <Pencil className="size-3" />
                </button>
              </span>
            )}
            {clip.kills.length > 0 && (
              <span className="flex shrink-0 items-center gap-1 text-xs text-muted-foreground tabular-nums">
                <Crosshair className="size-3" aria-label="Kills" />{" "}
                {clip.kills.length}
              </span>
            )}
          </div>
          <div className="-mt-1.5 flex w-full justify-between gap-3 text-xs text-muted-foreground tabular-nums">
            <span className="truncate">{clip.game}</span>
            <span className="shrink-0">
              {fmtSize(clip.size)} · {clip.time}
            </span>
          </div>
        </div>
      </ContextMenuTrigger>
      <ContextMenuContent
        onCloseAutoFocus={(e) => {
          if (!wantsName.current) return
          // The menu would take the focus back from the name.
          e.preventDefault()
          wantsName.current = false
          startNaming()
        }}
      >
        <ContextMenuItem onSelect={() => (wantsName.current = true)}>
          <Pencil /> Rename
        </ContextMenuItem>
        <ContextMenuItem onSelect={onFavorite}>
          <Star className={cn(clip.favorite && "fill-current")} />
          {clip.favorite ? "Unfavorite" : "Favorite"}
        </ContextMenuItem>
        <ContextMenuItem onSelect={onShow}>
          <FolderOpen /> Show in folder
        </ContextMenuItem>
        <ContextMenuItem variant="destructive" onSelect={onDelete}>
          <Trash2 /> {deletes > 1 ? `Delete ${deletes} clips` : "Delete"}
        </ContextMenuItem>
      </ContextMenuContent>
    </ContextMenu>
  )
}

export function ClipsPage({
  clips,
  rename,
  remove,
  favorite,
  show,
  exportClip,
  clipKey,
  openId,
  setOpenId,
}: {
  clips: Clip[]
  rename: (clip: Clip, title: string) => void
  remove: (clips: Clip[]) => void
  favorite: (clips: Clip[], on: boolean) => void
  show: (clip: Clip) => void
  exportClip: ExportClip
  clipKey: string
  openId: string | null
  setOpenId: (id: string | null) => void
}) {
  const [query, setQuery] = useState("")
  const [game, setGame] = useState("all")
  const [starred, setStarred] = useState(false)

  const [order, setOrder] = useState(
    () => localStorage.getItem("clip-order") ?? "newest"
  )
  const [picked, setPicked] = useState<ReadonlySet<string>>(new Set())
  /** Where a selection with Shift starts. */
  const anchor = useRef<string | null>(null)

  const open = clips.find((c) => c.id === openId)
  const games = [...new Set(clips.map((c) => c.game))].sort()
  const shown = clips.filter(
    (c) =>
      (game === "all" || c.game === game) &&
      (!starred || c.favorite) &&
      `${c.title} ${c.game}`.toLowerCase().includes(query.trim().toLowerCase())
  )
  if (order === "oldest") shown.reverse()
  // Never those that a search hides.
  const selected = shown.filter((c) => picked.has(c.id))
  const selecting = selected.length > 0
  const allStarred = selected.every((c) => c.favorite)

  const clear = () => setPicked(new Set())
  const selectAll = () => setPicked(new Set(shown.map((c) => c.id)))
  const select = (clip: Clip, range: boolean) => {
    const from = shown.findIndex((c) => c.id === anchor.current)
    const to = shown.indexOf(clip)
    const next = new Set(selected.map((c) => c.id))
    if (range && from >= 0)
      for (const c of shown.slice(Math.min(from, to), Math.max(from, to) + 1))
        next.add(c.id)
    else if (!next.delete(clip.id)) next.add(clip.id)
    anchor.current = clip.id
    setPicked(next)
  }
  const removeAll = (gone: Clip[]) => {
    remove(gone)
    clear()
  }

  useEffect(() => {
    if (open) return
    const onKey = (e: KeyboardEvent) => {
      const el = e.target as HTMLElement
      if (el.closest("input, [role=menu], [role=listbox]")) return
      if (e.key.toLowerCase() === "a" && e.ctrlKey) selectAll()
      else if (e.key === "Escape" && selecting) clear()
      else if (e.key === "Delete" && selecting) removeAll(selected)
      else return
      e.preventDefault()
    }
    window.addEventListener("keydown", onKey)
    return () => window.removeEventListener("keydown", onKey)
  })

  if (open)
    return (
      <ClipEditor
        key={open.id}
        clip={open}
        onBack={() => setOpenId(null)}
        onRename={(title) => rename(open, title)}
        exportClip={exportClip}
      />
    )

  const days = [...new Set(shown.map((c) => c.day))]

  return (
    <div className="flex h-full flex-col">
      {selecting && (
        <div className="flex items-center gap-2 px-6 pt-5 pb-4">
          <h1 className="text-lg font-semibold tabular-nums">
            {selected.length} selected
          </h1>
          <span className="mr-auto pl-1 text-sm text-muted-foreground tabular-nums">
            {fmtSize(selected.reduce((sum, c) => sum + c.size, 0))}
          </span>
          {selected.length < shown.length && (
            <Button variant="secondary" onClick={selectAll}>
              Select all
            </Button>
          )}
          <Button
            variant="secondary"
            onClick={() => favorite(selected, !allStarred)}
          >
            <Star className={cn(allStarred && "fill-current")} />
            {allStarred ? "Unfavorite" : "Favorite"}
          </Button>
          <Button variant="destructive" onClick={() => removeAll(selected)}>
            <Trash2 /> Delete
          </Button>
          <Button
            variant="ghost"
            size="icon"
            aria-label="Clear selection"
            onClick={clear}
          >
            <X />
          </Button>
        </div>
      )}
      <div
        className={cn(
          "flex items-center gap-2 px-6 pt-5 pb-4",
          selecting && "hidden"
        )}
      >
        <h1 className="text-lg font-semibold">Clips</h1>
        <span className="mr-auto pl-1 text-sm text-muted-foreground tabular-nums">
          {shown.length > 0 &&
            fmtSize(shown.reduce((sum, c) => sum + c.size, 0))}
        </span>
        <Button
          variant="ghost"
          size="icon"
          aria-label="Only favorites"
          title="Only favorites"
          aria-pressed={starred}
          onClick={() => setStarred(!starred)}
          className={cn(!starred && "text-muted-foreground")}
        >
          <Star className={cn(starred && "fill-current")} />
        </Button>
        <div className="relative">
          <Search className="pointer-events-none absolute top-2 left-2.5 size-4 text-muted-foreground" />
          <Input
            aria-label="Search clips"
            placeholder="Search"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            className="w-52 pl-8"
          />
        </div>
        <Select value={game} onValueChange={setGame}>
          <SelectTrigger className="w-44" aria-label="Game">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value="all">All games</SelectItem>
            {games.map((g) => (
              <SelectItem key={g} value={g}>
                {g}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
        <Select
          value={order}
          onValueChange={(o) => {
            setOrder(o)
            localStorage.setItem("clip-order", o)
          }}
        >
          <SelectTrigger className="w-36" aria-label="Order">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value="newest">Newest first</SelectItem>
            <SelectItem value="oldest">Oldest first</SelectItem>
          </SelectContent>
        </Select>
      </div>
      <div
        data-scroll
        className="min-h-0 flex-1 [scrollbar-gutter:stable] overflow-y-auto pr-3.5 pb-8 pl-6"
      >
        {shown.length === 0 && (
          <p className="pt-24 text-center text-sm text-muted-foreground">
            {clips.length
              ? starred && !clips.some((c) => c.favorite)
                ? "No favorites yet"
                : "No matches"
              : clipKey
                ? `Press ${clipKey} in game to save your first clip`
                : "No clips yet"}
          </p>
        )}
        {days.map((day) => (
          <section key={day} className="mb-9">
            <h2 className="mb-3 text-sm font-medium text-muted-foreground">
              {day}
            </h2>
            <div className="grid grid-cols-[repeat(auto-fill,minmax(19rem,1fr))] gap-x-5 gap-y-7">
              {shown
                .filter((c) => c.day === day)
                .map((c) => (
                  <ClipCard
                    key={c.id}
                    clip={c}
                    selected={picked.has(c.id)}
                    selecting={selecting}
                    onOpen={(e) => {
                      if (selecting || e.ctrlKey || e.shiftKey)
                        select(c, e.shiftKey)
                      else setOpenId(c.id)
                    }}
                    onSelect={(e) => select(c, e.shiftKey)}
                    onRename={(title) => rename(c, title)}
                    onFavorite={() => favorite([c], !c.favorite)}
                    deletes={picked.has(c.id) ? selected.length : 1}
                    onDelete={() =>
                      removeAll(picked.has(c.id) ? selected : [c])
                    }
                    onShow={() => show(c)}
                  />
                ))}
            </div>
          </section>
        ))}
      </div>
    </div>
  )
}
