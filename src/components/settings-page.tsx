import { useEffect, useState } from "react"
import { FolderOpen } from "lucide-react"
import { invoke, isTauri } from "@tauri-apps/api/core"
import { toast } from "sonner"
import { Button } from "@/components/ui/button"
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select"
import { Slider } from "@/components/ui/slider"
import { Switch } from "@/components/ui/switch"
import { mbps, type Prefs } from "@/lib/prefs"
import { version, type useUpdate } from "@/lib/update"

function Panel({
  title,
  children,
}: {
  title: string
  children: React.ReactNode
}) {
  return (
    <section className="overflow-hidden rounded-lg border bg-card">
      <h2 className="flex h-8 items-center bg-muted px-4 text-xs font-semibold">
        {title}
      </h2>
      <div className="flex flex-col gap-1.5 px-4 py-3">{children}</div>
    </section>
  )
}

function Row({
  label,
  note,
  children,
}: {
  label: string
  note?: string
  children: React.ReactNode
}) {
  return (
    <div className="flex min-h-8 items-center justify-between gap-4 text-sm">
      <span className="shrink-0">{label}</span>
      {note && (
        <span
          title={note}
          className="mr-auto min-w-0 truncate text-xs text-muted-foreground"
        >
          {note}
        </span>
      )}
      {children}
    </div>
  )
}

function Pick({
  label,
  options,
  initial,
  onChange,
}: {
  label: string
  options: string[]
  initial?: string
  onChange?: (v: string) => void
}) {
  return (
    <Select defaultValue={initial ?? options[0]} onValueChange={onChange}>
      <SelectTrigger className="w-40" aria-label={label}>
        <SelectValue />
      </SelectTrigger>
      <SelectContent>
        {options.map((o) => (
          <SelectItem key={o} value={o}>
            {o}
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  )
}

function Toggle({
  label,
  note,
  on,
  onChange,
}: {
  label: string
  note?: string
  on: boolean
  onChange: (on: boolean) => void
}) {
  return (
    <Row label={label} note={note}>
      <Switch checked={on} onCheckedChange={onChange} aria-label={label} />
    </Row>
  )
}

/** The place in the list is the number of kills. */
const KILL_CLIPS = [
  "Never, only mark",
  "1 kill",
  "2 kills",
  "3 kills",
  "4 kills",
  "5 kills",
]

const QUALITY = {
  standard: "Standard",
  high: "High",
  highest: "Highest",
  custom: "Custom",
}

const size = (mb: number) =>
  mb < 1000 ? `${Math.round(mb / 10) * 10} MB` : `${(mb / 1000).toFixed(1)} GB`

/** Only counts once it is let go, since a new rate starts the replay over. */
function Bitrate({
  initial,
  onChange,
}: {
  initial: number
  onChange: (v: number) => void
}) {
  const [now, setNow] = useState(initial)
  return (
    <Row label="Bitrate">
      <div className="flex w-56 items-center gap-3">
        <Slider
          aria-label="Bitrate"
          min={5}
          max={200}
          step={5}
          value={[now]}
          onValueChange={([v]) => setNow(v)}
          onValueCommit={([v]) => onChange(v)}
        />
        <span className="w-16 shrink-0 text-right tabular-nums">
          {now} Mbps
        </span>
      </div>
    </Row>
  )
}

function Hotkey({
  label,
  initial,
  onChange,
}: {
  label: string
  initial: string
  onChange: (keys: string) => void
}) {
  const [keys, setKeys] = useState(initial)
  const [listening, setListening] = useState(false)
  useEffect(() => {
    if (!listening) return
    const onKey = (e: KeyboardEvent) => {
      e.preventDefault()
      e.stopPropagation()
      if (["Control", "Alt", "Shift", "Meta"].includes(e.key)) return
      if (e.key === "Backspace") {
        setKeys("")
        onChange("")
      } else if (e.key !== "Escape") {
        const mods = [
          e.ctrlKey && "Ctrl",
          e.altKey && "Alt",
          e.shiftKey && "Shift",
        ].filter(Boolean)
        // Anything else alone would no longer work for typing.
        if (!mods.length && !/^(F\d|Numpad|Pause|Insert)/.test(e.code)) return
        const next = [...mods, e.code.replace(/^(Key|Digit)/, "")].join("+")
        setKeys(next)
        onChange(next)
      }
      setListening(false)
    }
    window.addEventListener("keydown", onKey, true)
    return () => window.removeEventListener("keydown", onKey, true)
  }, [listening, onChange])
  return (
    <Row label={label}>
      <Button
        variant="outline"
        className="w-40"
        title="Backspace clears it"
        onClick={() => setListening(true)}
        onBlur={() => setListening(false)}
      >
        {listening ? "Press keys" : keys || "None"}
      </Button>
    </Row>
  )
}

export function SettingsPage({
  prefs,
  setPrefs,
  cs2Heard,
  update,
  showNews,
}: {
  prefs: Prefs
  setPrefs: (p: Partial<Prefs>) => void
  /** The game has sent something since it was turned on. */
  cs2Heard: boolean
  update: ReturnType<typeof useUpdate>
  showNews: () => void
}) {
  const [folder, setFolder] = useState("Videos\\Bareline")
  useEffect(() => {
    if (isTauri()) void invoke<string>("clips_folder").then(setFolder)
  }, [prefs.folder])
  // Windows keeps this one, and Task Manager can change it too.
  const [startup, setStartup] = useState(false)
  useEffect(() => {
    if (isTauri()) void invoke<boolean>("startup_get").then(setStartup)
  }, [])
  const changeStartup = async (on: boolean) => {
    try {
      if (isTauri()) await invoke("startup_set", { on })
      setStartup(on)
    } catch (e) {
      toast.error(String(e))
    }
  }
  const setCs2 = async (cs2: boolean) => {
    try {
      if (isTauri()) await invoke("clips_cs2", { on: cs2 })
      setPrefs({ cs2 })
      if (cs2) toast("Restart Counter-Strike 2 if it's open")
    } catch (e) {
      toast.error(String(e))
    }
  }
  const setRocketLeague = async (rocketLeague: boolean) => {
    try {
      if (isTauri()) await invoke("clips_rocket_league", { on: rocketLeague })
      setPrefs({ rocketLeague })
      if (rocketLeague) toast("Restart Rocket League if it's open")
    } catch (e) {
      toast.error(String(e))
    }
  }
  const pick = async () => {
    const to = isTauri() && (await invoke<string | null>("clips_pick"))
    if (to) setPrefs({ folder: to })
  }

  const rate = mbps(prefs)
  // The replay is kept there until it is saved.
  const memory = prefs.replay ? (rate * prefs.clipSeconds) / 8 : 0

  return (
    <div className="h-full overflow-y-auto">
      <h1 className="sr-only">Settings</h1>
      <div className="mx-auto grid max-w-5xl grid-cols-2 gap-4 p-6">
        <div className="flex min-w-0 flex-col gap-4 [&>:last-child]:grow">
          <Panel title="Recording">
            <Row
              label="Clip length"
              note={memory >= 1000 ? `${size(memory)} of memory` : undefined}
            >
              <div className="flex w-56 items-center gap-3">
                <Slider
                  aria-label="Clip length"
                  min={15}
                  max={300}
                  step={15}
                  value={[prefs.clipSeconds]}
                  onValueChange={([v]) => setPrefs({ clipSeconds: v })}
                />
                <span className="w-10 shrink-0 text-right tabular-nums">
                  {prefs.clipSeconds}s
                </span>
              </div>
            </Row>
            <Row label="Resolution">
              <Pick
                label="Resolution"
                options={["Same as game", "1440p", "1080p", "720p"]}
                initial={prefs.height ? `${prefs.height}p` : undefined}
                onChange={(v) => setPrefs({ height: parseInt(v) || 0 })}
              />
            </Row>
            <Row label="Frame rate">
              <Pick
                label="Frame rate"
                options={["30 fps", "60 fps", "120 fps"]}
                initial={`${prefs.fps} fps`}
                onChange={(v) => setPrefs({ fps: parseInt(v) })}
              />
            </Row>
            <Row label="Encoder">
              <Pick
                label="Encoder"
                options={["H.264", "HEVC"]}
                initial={prefs.codec === "hevc" ? "HEVC" : "H.264"}
                onChange={(v) =>
                  setPrefs({ codec: v === "HEVC" ? "hevc" : "h264" })
                }
              />
            </Row>
            <Row label="Quality" note={`About ${size(rate * 7.5)} a minute`}>
              <Pick
                label="Quality"
                options={Object.values(QUALITY)}
                initial={QUALITY[prefs.quality]}
                onChange={(v) =>
                  setPrefs({ quality: v.toLowerCase() as Prefs["quality"] })
                }
              />
            </Row>
            {prefs.quality === "custom" && (
              <Bitrate
                initial={prefs.bitrate}
                onChange={(bitrate) => setPrefs({ bitrate })}
              />
            )}
            <Toggle
              label="Show a card when a game starts or ends"
              on={prefs.card}
              onChange={(card) => setPrefs({ card })}
            />
            <Row label="Folder" note={folder}>
              <Button variant="outline" onClick={pick}>
                <FolderOpen /> Change
              </Button>
            </Row>
          </Panel>
          <Panel title="App">
            <Row label="Theme">
              <Pick
                label="Theme"
                options={["Dark", "Light"]}
                initial={prefs.theme}
                onChange={(v) => setPrefs({ theme: v as Prefs["theme"] })}
              />
            </Row>
            <Row label="Layout">
              <Pick
                label="Layout"
                options={["Compact", "Standard"]}
                initial={prefs.layout}
                onChange={(v) => setPrefs({ layout: v as Prefs["layout"] })}
              />
            </Row>
            <Row label="First tab">
              <Pick
                label="First tab"
                options={["Audio", "Clips"]}
                initial={prefs.firstTab}
                onChange={(v) => setPrefs({ firstTab: v as Prefs["firstTab"] })}
              />
            </Row>
            <Toggle
              label="Start with Windows"
              on={startup}
              onChange={changeStartup}
            />
            <Toggle
              label="Close to tray"
              on={prefs.closeToTray}
              onChange={(closeToTray) => setPrefs({ closeToTray })}
            />
            <Row label="Version" note={version}>
              <div className="flex shrink-0 gap-2">
                <Button variant="ghost" onClick={showNews}>
                  What's new
                </Button>
                {update.ready ? (
                  <Button onClick={update.install}>
                    Restart to get {update.ready}
                  </Button>
                ) : (
                  <Button
                    variant="outline"
                    disabled={update.looking}
                    onClick={update.look}
                  >
                    {update.looking ? "Checking" : "Check for updates"}
                  </Button>
                )}
              </div>
            </Row>
          </Panel>
        </div>
        <div className="flex min-w-0 flex-col gap-4 [&>:last-child]:grow">
          <Panel title="Kills">
            <Toggle
              label="Counter-Strike 2"
              note={prefs.cs2 && cs2Heard ? "Connected" : undefined}
              on={prefs.cs2}
              onChange={setCs2}
            />
            <Toggle
              label="League of Legends"
              on={prefs.league}
              onChange={(league) => setPrefs({ league })}
            />
            <Toggle
              label="Overwatch"
              on={prefs.overwatch}
              onChange={(overwatch) => setPrefs({ overwatch })}
            />
            <Toggle
              label="Rocket League"
              note={prefs.killClips ? "Clips every goal" : undefined}
              on={prefs.rocketLeague}
              onChange={setRocketLeague}
            />
            <Toggle
              label="Valorant"
              on={prefs.valorant}
              onChange={(valorant) => setPrefs({ valorant })}
            />
            <div className="-mx-4 my-1.5 h-px bg-border" />
            <Row label="Save a clip after">
              <Pick
                label="Save a clip after"
                options={KILL_CLIPS}
                initial={KILL_CLIPS[prefs.killClips]}
                onChange={(v) => setPrefs({ killClips: KILL_CLIPS.indexOf(v) })}
              />
            </Row>
          </Panel>
          <Panel title="Hotkeys">
            <Hotkey
              label="Save clip"
              initial={prefs.clipKey}
              onChange={(clipKey) => setPrefs({ clipKey })}
            />
            <Hotkey
              label="Start or stop recording"
              initial={prefs.recordKey}
              onChange={(recordKey) => setPrefs({ recordKey })}
            />
            <Hotkey
              label="Mute mic"
              initial={prefs.micKey}
              onChange={(micKey) => setPrefs({ micKey })}
            />
          </Panel>
        </div>
      </div>
    </div>
  )
}
