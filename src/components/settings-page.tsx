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
import type { Prefs } from "@/lib/prefs"
import { version, type useUpdate } from "@/lib/update"

function Section({
  title,
  children,
}: {
  title: string
  children: React.ReactNode
}) {
  return (
    <section className="grid grid-cols-[9rem_1fr] gap-6 border-b py-7 last:border-0 [h1+&]:pt-0">
      <h2 className="flex h-8 items-center self-start text-sm font-semibold">
        {title}
      </h2>
      <div className="flex flex-col gap-4">{children}</div>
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
    <div className="flex min-h-8 items-center justify-between gap-6 text-sm">
      <span>
        {label}
        {note && (
          <span className="ml-2 text-xs text-muted-foreground">{note}</span>
        )}
      </span>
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
    <Row label={label}>
      <Select defaultValue={initial ?? options[0]} onValueChange={onChange}>
        <SelectTrigger className="w-44" aria-label={label}>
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
        className="w-44"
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

  return (
    <div className="h-full overflow-y-auto">
      <div className="mx-auto max-w-2xl px-6 py-8">
        <h1 className="sr-only">Settings</h1>
        <Section title="Recording">
          <Row label="Clip length">
            <div className="flex w-64 items-center gap-4">
              <Slider
                aria-label="Clip length"
                min={15}
                max={300}
                step={15}
                value={[prefs.clipSeconds]}
                onValueChange={([v]) => setPrefs({ clipSeconds: v })}
              />
              <span className="w-12 text-right text-muted-foreground tabular-nums">
                {prefs.clipSeconds}s
              </span>
            </div>
          </Row>
          <Pick
            label="Resolution"
            options={["Same as game", "1440p", "1080p", "720p"]}
            initial={prefs.height ? `${prefs.height}p` : undefined}
            onChange={(v) => setPrefs({ height: parseInt(v) || 0 })}
          />
          <Pick
            label="Frame rate"
            options={["30 fps", "60 fps", "120 fps"]}
            initial={`${prefs.fps} fps`}
            onChange={(v) => setPrefs({ fps: parseInt(v) })}
          />
          <Pick
            label="Encoder"
            options={["H.264", "HEVC"]}
            initial={prefs.codec === "hevc" ? "HEVC" : "H.264"}
            onChange={(v) =>
              setPrefs({ codec: v === "HEVC" ? "hevc" : "h264" })
            }
          />
          <Row label="Folder" note={folder}>
            <Button variant="outline" onClick={pick}>
              <FolderOpen /> Change
            </Button>
          </Row>
        </Section>
        <Section title="Auto clip kills">
          <Pick
            label="Save a clip after"
            options={KILL_CLIPS}
            initial={KILL_CLIPS[prefs.killClips]}
            onChange={(v) => setPrefs({ killClips: KILL_CLIPS.indexOf(v) })}
          />
          <Row
            label="Counter-Strike 2"
            note={prefs.cs2 && cs2Heard ? "Connected" : undefined}
          >
            <Switch
              checked={prefs.cs2}
              onCheckedChange={setCs2}
              aria-label="Counter-Strike 2"
            />
          </Row>
          <Row label="Overwatch">
            <Switch
              checked={prefs.overwatch}
              onCheckedChange={(overwatch) => setPrefs({ overwatch })}
              aria-label="Overwatch"
            />
          </Row>
          <Row label="Valorant">
            <Switch
              checked={prefs.valorant}
              onCheckedChange={(valorant) => setPrefs({ valorant })}
              aria-label="Valorant"
            />
          </Row>
          <Row label="League of Legends">
            <Switch
              checked={prefs.league}
              onCheckedChange={(league) => setPrefs({ league })}
              aria-label="League of Legends"
            />
          </Row>
          <Row
            label="Rocket League"
            note={prefs.killClips ? "Clips every goal" : undefined}
          >
            <Switch
              checked={prefs.rocketLeague}
              onCheckedChange={setRocketLeague}
              aria-label="Rocket League"
            />
          </Row>
        </Section>
        <Section title="Hotkeys">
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
        </Section>
        <Section title="App">
          <Pick
            label="Theme"
            options={["Dark", "Light"]}
            initial={prefs.theme}
            onChange={(v) => setPrefs({ theme: v as Prefs["theme"] })}
          />
          <Row label="Start with Windows">
            <Switch
              checked={startup}
              onCheckedChange={changeStartup}
              aria-label="Start with Windows"
            />
          </Row>
          <Row label="Close to tray">
            <Switch
              checked={prefs.closeToTray}
              onCheckedChange={(closeToTray) => setPrefs({ closeToTray })}
              aria-label="Close to tray"
            />
          </Row>
          <Row label="Version" note={version}>
            <div className="flex gap-2">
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
        </Section>
      </div>
    </div>
  )
}
