import { Activity, useCallback, useEffect, useState } from "react"
import { Circle, Copy, Minus, Square, X } from "lucide-react"
import { isTauri } from "@tauri-apps/api/core"
import { getCurrentWindow } from "@tauri-apps/api/window"
import { Button } from "@/components/ui/button"
import { Toaster } from "@/components/ui/sonner"
import { Switch } from "@/components/ui/switch"
import { TooltipProvider } from "@/components/ui/tooltip"
import { AudioPage } from "@/components/audio/audio-page"
import { Mark } from "@/components/mark"
import { ClipsPage } from "@/components/clips/clips-page"
import { News } from "@/components/news"
import { SettingsPage } from "@/components/settings-page"
import { saveClip, useClips, useRecording, useWanted } from "@/lib/clips"
import { fmtTime } from "@/lib/mock"
import { usePrefs } from "@/lib/prefs"
import { useUpdate } from "@/lib/update"
import { cn } from "@/lib/utils"

/** The app draws its own title bar, so these replace the Windows buttons. */
const WINDOW_BUTTONS = [
  ["Minimize", Minus, "minimize"],
  ["Maximize", Square, "toggleMaximize"],
  ["Close", X, "close"],
] as const

const PAGES = ["Audio", "Clips", "Settings"] as const
type Page = (typeof PAGES)[number]

/** Counts up while recording. */
function Since({ start }: { start: number }) {
  const [now, setNow] = useState(start)
  useEffect(() => {
    const tick = () => setNow(Date.now())
    tick()
    const timer = setInterval(tick, 1000)
    return () => clearInterval(timer)
  }, [start])
  return fmtTime(Math.max(0, now - start) / 1000)
}

function useMaximized() {
  const [maximized, set] = useState(false)
  useEffect(() => {
    if (!isTauri()) return
    const w = getCurrentWindow()
    const look = () => void w.isMaximized().then(set)
    look()
    const off = w.onResized(look)
    return () => void off.then((f) => f())
  }, [])
  return maximized
}

export default function App() {
  const maximized = useMaximized()
  const [page, setPage] = useState<Page>("Audio")
  const [prefs, setPrefs] = usePrefs()
  const { theme, replay } = prefs
  /** The clip in the editor. */
  const [openId, setOpenId] = useState<string | null>(null)
  const viewClip = useCallback((id: string) => {
    setOpenId(id)
    setPage("Clips")
  }, [])
  const viewClips = useCallback(() => {
    setOpenId(null)
    setPage("Clips")
  }, [])
  useWanted(viewClips)
  const clips = useClips(prefs.folder, viewClip)
  const recording = useRecording()
  const [news, setNews] = useState(false)
  const showNews = useCallback(() => setNews(true), [])
  const update = useUpdate(showNews)

  useEffect(() => {
    document.documentElement.classList.toggle("dark", theme === "Dark")
  }, [theme])

  return (
    <TooltipProvider>
      <div className="flex h-dvh min-w-[64rem] flex-col">
        <header
          data-tauri-drag-region
          className="flex h-12 shrink-0 items-center border-b bg-well pl-4"
        >
          <span
            data-tauri-drag-region
            className="mr-6 flex items-center gap-2 text-[17px] tracking-tight"
          >
            <Mark className="pointer-events-none size-4" />
            <span className="pointer-events-none">
              <b className="font-extrabold">bare</b>
              <span className="font-light">line</span>
            </span>
          </span>
          <nav className="flex h-full" aria-label="Pages">
            {PAGES.map((p) => (
              <button
                key={p}
                type="button"
                aria-current={page === p ? "page" : undefined}
                onClick={() => setPage(p)}
                className={cn(
                  "relative h-full px-3.5 text-sm font-medium text-muted-foreground transition-colors outline-none hover:text-foreground focus-visible:ring-3 focus-visible:ring-ring/50 focus-visible:ring-inset",
                  "after:absolute after:inset-x-3.5 after:-bottom-px after:h-0.5 after:bg-transparent",
                  page === p && "text-foreground after:bg-foreground"
                )}
              >
                {p}
              </button>
            ))}
          </nav>
          <div className="ml-auto flex items-center gap-4">
            <label className="flex items-center gap-2.5 text-sm">
              <Switch
                size="sm"
                checked={replay}
                onCheckedChange={(on) => setPrefs({ replay: on })}
              />
              <span className={cn(!replay && "text-muted-foreground")}>
                Replay
              </span>
              {replay && (
                <span className="max-w-48 truncate text-muted-foreground">
                  {recording.game ?? "No game"}
                </span>
              )}
            </label>
            <Button
              variant="secondary"
              disabled={!replay || !recording.game}
              onClick={saveClip}
              className="tabular-nums"
            >
              Clip last {prefs.clipSeconds}s
            </Button>
            <Button
              variant="secondary"
              disabled={!recording.game && !recording.recording}
              onClick={recording.record}
              aria-label={
                recording.recording ? "Stop recording" : "Start recording"
              }
              className="-ml-2 w-24 tabular-nums"
            >
              {recording.recording ? (
                <>
                  <Square className="size-2.5 fill-destructive text-destructive" />
                  <Since start={recording.recording} />
                </>
              ) : (
                <>
                  <Circle className="size-2.5 fill-destructive text-destructive" />
                  Record
                </>
              )}
            </Button>
          </div>
          <div className="ml-3 flex h-full">
            {WINDOW_BUTTONS.map(([label, Icon, action]) => (
              <button
                key={label}
                type="button"
                aria-label={
                  label === "Maximize" && maximized ? "Restore" : label
                }
                onClick={() => isTauri() && void getCurrentWindow()[action]()}
                className={cn(
                  "grid h-full w-11 place-items-center text-muted-foreground transition-colors outline-none hover:bg-muted hover:text-foreground focus-visible:ring-3 focus-visible:ring-ring/50 focus-visible:ring-inset",
                  label === "Close" && "hover:bg-destructive hover:text-white"
                )}
              >
                {label === "Maximize" && maximized ? (
                  // Two windows, as Windows shows it.
                  <Copy className="size-3 -scale-x-100" />
                ) : (
                  <Icon
                    className={label === "Maximize" ? "size-3" : "size-4"}
                  />
                )}
              </button>
            ))}
          </div>
        </header>
        <main className="min-h-0 flex-1">
          <Activity mode={page === "Audio" ? "visible" : "hidden"}>
            <AudioPage />
          </Activity>
          <Activity mode={page === "Clips" ? "visible" : "hidden"}>
            <ClipsPage
              {...clips}
              clipKey={prefs.clipKey}
              openId={openId}
              setOpenId={setOpenId}
            />
          </Activity>
          <Activity mode={page === "Settings" ? "visible" : "hidden"}>
            <SettingsPage
              cs2Heard={recording.cs2}
              prefs={prefs}
              setPrefs={setPrefs}
              update={update}
              showNews={showNews}
            />
          </Activity>
        </main>
      </div>
      <News open={news} onOpenChange={setNews} />
      <Toaster
        theme={theme === "Dark" ? "dark" : "light"}
        position="bottom-right"
      />
    </TooltipProvider>
  )
}
