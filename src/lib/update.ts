import { useCallback, useEffect, useState } from "react"
import { invoke, isTauri } from "@tauri-apps/api/core"
import { listen } from "@tauri-apps/api/event"
import { toast } from "sonner"
import { version } from "../../package.json"

export { version }

const install = () =>
  void invoke("update_install").catch((e) => toast.error(String(e)))

/** `showNews` opens the changelog. */
export function useUpdate(showNews: () => void) {
  /** The version that a restart would install. */
  const [ready, setReady] = useState<string | null>(null)
  const [looking, setLooking] = useState(false)

  useEffect(() => {
    if (!isTauri()) return
    const found = (v: string | null) => {
      setReady(v)
      if (v)
        toast(`Bareline ${v} is ready`, {
          id: "update",
          duration: Infinity,
          closeButton: true,
          action: { label: "Restart", onClick: install },
        })
    }
    const off = listen<string>("update", (e) => found(e.payload))
    void invoke<string | null>("update_ready").then(found)
    void invoke<boolean>("update_new").then((isNew) => {
      if (isNew)
        toast(`Updated to ${version}`, {
          duration: 10_000,
          action: { label: "What's new", onClick: showNews },
        })
    })
    return () => void off.then((f) => f())
  }, [showNews])

  const look = useCallback(async () => {
    setLooking(true)
    try {
      const v = isTauri() && (await invoke<string | null>("update_look"))
      if (!v) toast("You have the latest version")
    } catch {
      toast.error("Couldn't check for updates")
    }
    setLooking(false)
  }, [])

  return { ready, looking, look, install }
}
