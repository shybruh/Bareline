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
import { Slider } from "@/components/ui/slider"

/** In MB. Discord takes 20 for free. */
const SIZES = [20, 50, 100]
const OWN = "export-sizes"

/** Where the slider can stop: small steps for small sizes, larger ones after. */
const STOPS: number[] = []
for (let mb = 5; mb <= 1000;) {
  STOPS.push(mb)
  mb += mb < 30 ? 1 : mb < 100 ? 5 : mb < 200 ? 10 : mb < 500 ? 25 : 100
}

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
  const [stop, setStop] = useState(STOPS.indexOf(30))
  const size = STOPS[stop]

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
          <DropdownMenuItem onSelect={() => setAsking(true)}>
            Custom size…
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>

      <Dialog open={asking} onOpenChange={setAsking}>
        <DialogContent aria-describedby={undefined} className="sm:max-w-80">
          <DialogHeader>
            <DialogTitle>Custom size</DialogTitle>
          </DialogHeader>
          <div className="flex items-center gap-4">
            <Slider
              aria-label="Size"
              aria-valuetext={`${size} MB`}
              max={STOPS.length - 1}
              value={[stop]}
              onValueChange={([v]) => setStop(v)}
            />
            <span className="w-16 shrink-0 text-right text-base font-medium tabular-nums">
              {size} MB
            </span>
          </div>
          <Button
            onClick={() => {
              if (![...SIZES, ...own].includes(size)) keep([...own, size])
              setAsking(false)
              onExport(size)
            }}
          >
            Export
          </Button>
        </DialogContent>
      </Dialog>
    </>
  )
}
