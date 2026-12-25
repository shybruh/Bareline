import { useState } from "react"
import { toast } from "sonner"
import { Button } from "@/components/ui/button"
import { Switch } from "@/components/ui/switch"
import { setMicEffect } from "@/lib/audio"

/** Lets every app that uses the mic hear the effects. */
export function MicEverywhere({
  state,
  device,
}: {
  state: "off" | "on" | "old" | "broken"
  device: string
}) {
  const [busy, setBusy] = useState(false)
  const change = async (on: boolean) => {
    setBusy(true)
    const result = await setMicEffect(on, device).catch(() => "failed")
    setBusy(false)
    if (result === "done")
      toast.success(
        on ? "All apps now hear your effects" : "Mic is back to normal"
      )
    else if (result === "refused")
      toast.error("Windows didn't accept the effect, so it was removed")
    else if (result === "failed") toast.error("Couldn't change the mic")
  }
  return (
    <div className="flex h-6 shrink-0 items-center justify-between gap-2 text-xs">
      <label htmlFor="mic-everywhere">All apps</label>
      <span className="flex items-center gap-2">
        {(state === "old" || state === "broken") && (
          <Button
            size="xs"
            variant="secondary"
            disabled={busy}
            onClick={() => void change(true)}
          >
            {state === "old" ? "Update" : "Fix"}
          </Button>
        )}
        <Switch
          id="mic-everywhere"
          size="sm"
          title="Every app that uses this mic hears your effects"
          checked={state !== "off"}
          disabled={busy || device === "none"}
          onCheckedChange={(on) => void change(on)}
        />
      </span>
    </div>
  )
}
