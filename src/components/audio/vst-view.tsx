import { Button } from "@/components/ui/button"
import { openVst, retryVst, type VstStatus } from "@/lib/audio"

const PROBLEMS: Partial<Record<VstStatus, string>> = {
  missing: "File not found",
  instrument: "This is an instrument, not an effect",
  refused: "Couldn't load this plugin",
  crashed: "Crashed last time",
}

export function VstView({
  id,
  status = "loading",
}: {
  id: string
  status?: VstStatus
}) {
  const problem = PROBLEMS[status]
  return (
    <div className="flex flex-1 flex-col items-center justify-center gap-3 rounded-md bg-well p-2 text-center text-xs text-muted-foreground">
      {problem}
      {status === "loading" && "Loading…"}
      {status === "ready" && (
        <Button size="sm" variant="secondary" onClick={() => openVst(id)}>
          Open
        </Button>
      )}
      {(status === "crashed" || status === "refused") && (
        <Button size="sm" variant="secondary" onClick={() => retryVst(id)}>
          Try again
        </Button>
      )}
    </div>
  )
}
