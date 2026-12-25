import { useState } from "react"
import { X } from "lucide-react"
import { Button } from "@/components/ui/button"
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu"
import { Input } from "@/components/ui/input"

/** In MB. Discord takes 20 for free. */
const SIZES = [20, 50, 100]
const LARGEST = 10_000
const OWN = "export-sizes"

export function ExportMenu({
  progress,
  onExport,
}: {
  /** In percent, or null when there is nothing going on. */
  progress: number | null
  /** The limit is in MB, or null for none. */
  onExport: (limit: number | null) => void
}) {
  const [own, setOwn] = useState<number[]>(() =>
    JSON.parse(localStorage.getItem(OWN) ?? "[]")
  )
  const [asking, setAsking] = useState(false)
  const [text, setText] = useState("")
  const size = Number(text)
  const valid = Number.isInteger(size) && size >= 1 && size <= LARGEST

  const keep = (sizes: number[]) => {
    localStorage.setItem(OWN, JSON.stringify(sizes))
    setOwn(sizes)
  }

  return (
    <>
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <Button className="w-28 tabular-nums" disabled={progress !== null}>
            {progress === null ? "Export" : `${Math.round(progress)}%`}
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent align="end">
          {[...SIZES, ...own]
            .sort((a, b) => a - b)
            .map((mb) => {
              const remove = () => keep(own.filter((s) => s !== mb))
              return (
                <DropdownMenuItem
                  key={mb}
                  onSelect={() => onExport(mb)}
                  onKeyDown={(e) => {
                    if (e.key === "Delete" && own.includes(mb)) remove()
                  }}
                >
                  {mb} MB
                  {own.includes(mb) && (
                    <button
                      type="button"
                      tabIndex={-1}
                      aria-label={`Remove ${mb} MB`}
                      className="-my-1 ml-auto rounded-sm p-1 opacity-60 hover:opacity-100"
                      // The menu would take these as picking the size.
                      onPointerDown={(e) => e.stopPropagation()}
                      onPointerUp={(e) => e.stopPropagation()}
                      onClick={(e) => {
                        e.stopPropagation()
                        remove()
                      }}
                    >
                      <X className="size-3.5" />
                    </button>
                  )}
                </DropdownMenuItem>
              )
            })}
          <DropdownMenuItem onSelect={() => onExport(null)}>
            Full quality
          </DropdownMenuItem>
          <DropdownMenuItem
            onSelect={() => {
              setText("")
              setAsking(true)
            }}
          >
            Custom size…
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>

      <Dialog open={asking} onOpenChange={setAsking}>
        <DialogContent aria-describedby={undefined} className="sm:max-w-72">
          <DialogHeader>
            <DialogTitle>Custom size</DialogTitle>
          </DialogHeader>
          <form
            className="flex items-center gap-2"
            onSubmit={(e) => {
              e.preventDefault()
              if (!valid) return
              if (![...SIZES, ...own].includes(size)) keep([...own, size])
              setAsking(false)
              onExport(size)
            }}
          >
            <Input
              autoFocus
              inputMode="numeric"
              aria-label="Size in MB"
              value={text}
              onChange={(e) =>
                setText(e.target.value.replace(/\D/g, "").slice(0, 5))
              }
            />
            <span className="text-muted-foreground">MB</span>
            <Button type="submit" className="ml-2" disabled={!valid}>
              Export
            </Button>
          </form>
        </DialogContent>
      </Dialog>
    </>
  )
}
