import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import { RELEASES } from "@/lib/changelog"

const fmtDate = (date: string) =>
  new Date(`${date}T00:00`).toLocaleDateString(undefined, {
    dateStyle: "medium",
  })

/** The changelog. */
export function News({
  open,
  onOpenChange,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
}) {
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        aria-describedby={undefined}
        className="gap-0 p-0 sm:max-w-lg"
      >
        <DialogHeader className="border-b px-5 py-4">
          <DialogTitle>What's new</DialogTitle>
        </DialogHeader>
        <div
          tabIndex={0}
          className="flex max-h-[60vh] flex-col gap-8 overflow-y-auto px-5 py-5 outline-none"
        >
          {RELEASES.map((r) => (
            <section key={r.version} className="flex flex-col gap-4">
              <h3 className="flex items-baseline justify-between text-base font-semibold">
                {r.version}
                <span className="text-xs font-normal text-muted-foreground">
                  {r.date && fmtDate(r.date)}
                </span>
              </h3>
              {r.intro.map((p) => (
                <p key={p}>{p}</p>
              ))}
              {r.parts.map((part) => (
                <div key={part.title} className="flex flex-col gap-1.5">
                  <h4 className="font-medium">{part.title}</h4>
                  <ul className="flex list-disc flex-col gap-1 pl-4 text-muted-foreground marker:text-border">
                    {part.items.map((item) => (
                      <li key={item}>{item}</li>
                    ))}
                  </ul>
                </div>
              ))}
            </section>
          ))}
        </div>
      </DialogContent>
    </Dialog>
  )
}
