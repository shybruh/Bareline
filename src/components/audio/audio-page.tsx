import { useRef, useState } from "react"
import { Headphones, Mic, MicOff, Volume2, VolumeX } from "lucide-react"
import { toast } from "sonner"
import { useAudio, type FoundVst } from "@/lib/audio"
import { fakeMeter, meterLevel } from "@/lib/live"
import {
  MAIN,
  MIC_PRESETS,
  NONE,
  PRESETS,
  SYSTEM,
  channelColor,
  type Channel,
  type ChannelId,
  type Device as AudioDevice,
} from "@/lib/mock"
import {
  MAX_VSTS,
  PLUGINS,
  PLUGIN_TYPES,
  idOf,
  makePlugin,
  makeVst,
  nameOf,
  type Plugin,
} from "@/lib/plugins"
import { cn } from "@/lib/utils"
import { AddEffect } from "./add-effect"
import { Device } from "./device"
import { EqEditor } from "./eq-editor"
import { Fader } from "./fader"
import { MicEverywhere } from "./mic-everywhere"
import { Pick } from "./pick"
import { PluginView } from "./plugin-view"
import { Split } from "./split"
import { AppSlots, MiniToggle, Strip } from "./strip"
import { VstView } from "./vst-view"

const NEUTRAL = "var(--foreground)"

const WIDTHS = ["", "w-44", "w-36", "w-56", "w-56", "w-56", "w-56", "w-72"]

function IO({
  label,
  of,
  ...pick
}: {
  label: "Input" | "Output"
  of: string
  value: string
  options: AudioDevice[]
  onChange: (v: string) => void
}) {
  return (
    <div className="flex shrink-0 flex-col gap-0.5 text-[0.6875rem] text-muted-foreground">
      {label}
      <Pick
        label={`${of} ${label.toLowerCase()}`}
        className="w-full"
        {...pick}
      />
    </div>
  )
}

export function AudioPage() {
  const [selected, setSelected] = useState<ChannelId>("game")
  const [dragging, setDragging] = useState<string | null>(null)
  const rack = useRef<HTMLDivElement>(null)

  const { mixer, setMixer, world, apps, moveApp } = useAudio(selected)
  const { channels, main, solo, listening } = mixer
  const set = (p: Partial<typeof mixer>) => setMixer((m) => ({ ...m, ...p }))
  const setChannels = (f: (all: Channel[]) => Channel[]) =>
    setMixer((m) => ({ ...m, channels: f(m.channels) }))
  const setMain = (main: typeof mixer.main) => set({ main })

  const c = channels.find((x) => x.id === selected)!
  const patch = (id: ChannelId, p: Partial<Channel>) =>
    setChannels((all) => all.map((x) => (x.id === id ? { ...x, ...p } : x)))

  const audible = (ch: Channel) =>
    !ch.muted &&
    (ch.id === "mic" ||
      ((!solo || solo === ch.id) &&
        apps.some((a) => a.channel === ch.id && a.live)))
  const level = (ch: Channel, t: number) =>
    audible(ch) ? (fakeMeter(ch.id, t) * ch.volume) / 100 : 0
  const mainLevel = (t: number) =>
    main.muted
      ? 0
      : (Math.max(
          ...channels
            .filter((ch) =>
              ch.id === "mic" ? listening : ch.output === MAIN.id
            )
            .map((ch) => level(ch, t)),
          0
        ) *
          main.volume) /
        100

  const color = channelColor(c.id)
  const presets = c.id === "mic" ? MIC_PRESETS : PRESETS

  const setChain = (id: ChannelId, f: (chain: Plugin[]) => Plugin[]) =>
    setChannels((all) =>
      all.map((x) => (x.id === id ? { ...x, chain: f(x.chain) } : x))
    )
  const update = (id: string, p: Partial<Plugin>) =>
    setChain(c.id, (all) =>
      all.map((x) => (idOf(x) === id ? { ...x, ...p } : x))
    )
  const reorder = (id: string, to: number) =>
    setChain(c.id, (all) => {
      const rest = all.filter((x) => idOf(x) !== id)
      return rest.toSpliced(
        Math.max(0, to),
        0,
        all.find((x) => idOf(x) === id)!
      )
    })
  const add = (plugin: Plugin) => {
    setChain(c.id, (all) => [...all, plugin])
    requestAnimationFrame(() =>
      rack.current?.scrollTo({ left: 1e5, behavior: "smooth" })
    )
  }
  const remove = (plugin: Plugin, i: number) => {
    const from = c.id
    const id = idOf(plugin)
    setChain(from, (all) => all.filter((x) => idOf(x) !== id))
    toast(`Removed ${nameOf(plugin)}`, {
      action: {
        label: "Undo",
        onClick: () =>
          setChain(from, (all) =>
            all.some((x) => idOf(x) === id) ? all : all.toSpliced(i, 0, plugin)
          ),
      },
    })
  }
  const missing = PLUGIN_TYPES.filter((t) => !c.chain.some((x) => x.type === t))
  const vsts = c.chain.filter((x) => x.type === "vst").length

  const strips = (
    <>
      {channels.map((ch) => {
        const isMic = ch.id === "mic"
        const On = isMic ? Mic : Volume2
        const Off = isMic ? MicOff : VolumeX
        return (
          <Strip
            key={ch.id}
            name={ch.name}
            color={channelColor(ch.id)}
            selected={ch.id === selected}
            replaced={world.replaced.includes(ch.id)}
            onSelect={() => setSelected(ch.id)}
            onDropApp={isMic ? undefined : (id) => moveApp(id, ch.id)}
            fader={
              <>
                <Fader
                  label={ch.name}
                  value={ch.volume}
                  color={channelColor(ch.id)}
                  dim={ch.muted}
                  level={(t, side) =>
                    meterLevel(ch.id, side, () => level(ch, t + side * 0.035))
                  }
                  onChange={(volume) => patch(ch.id, { volume })}
                />
                <div className="flex gap-1">
                  <MiniToggle
                    label={ch.muted ? `Unmute ${ch.name}` : `Mute ${ch.name}`}
                    on={!ch.muted}
                    color={channelColor(ch.id)}
                    onClick={() => patch(ch.id, { muted: !ch.muted })}
                  >
                    {ch.muted ? <Off /> : <On />}
                  </MiniToggle>
                  {isMic ? (
                    <MiniToggle
                      label="Hear yourself"
                      on={listening}
                      color={NEUTRAL}
                      onClick={() => set({ listening: !listening })}
                    >
                      <Headphones
                        className={listening ? "text-background" : undefined}
                      />
                    </MiniToggle>
                  ) : (
                    <MiniToggle
                      label={`Solo ${ch.name}`}
                      on={solo === ch.id}
                      color={NEUTRAL}
                      onClick={() =>
                        set({ solo: solo === ch.id ? null : ch.id })
                      }
                    >
                      <span
                        className={
                          solo === ch.id ? "text-background" : undefined
                        }
                      >
                        S
                      </span>
                    </MiniToggle>
                  )}
                </div>
              </>
            }
          >
            {isMic ? (
              <div className="flex-1" />
            ) : (
              <AppSlots
                channel={ch.id}
                apps={apps.filter((a) => a.channel === ch.id)}
                others={apps
                  .filter((a) => a.channel !== ch.id)
                  .sort((a, b) => +!!a.channel - +!!b.channel)}
                targets={channels.filter(
                  (x) => x.id !== "mic" && x.id !== ch.id
                )}
                onMove={moveApp}
              />
            )}
            {isMic && (
              <MicEverywhere state={world.mic} device={ch.input ?? "none"} />
            )}
            {isMic && (
              <IO
                of={ch.name}
                label="Input"
                value={ch.input!}
                options={[NONE, SYSTEM, ...world.inputs]}
                onChange={(input) => patch(ch.id, { input })}
              />
            )}
            <IO
              of={ch.name}
              label="Output"
              value={ch.output}
              options={
                isMic ? [NONE, ...world.outputs] : [MAIN, ...world.outputs]
              }
              onChange={(output) => patch(ch.id, { output })}
            />
          </Strip>
        )
      })}
      <Strip
        name={MAIN.name}
        fader={
          <>
            <Fader
              label={MAIN.name}
              value={main.volume}
              color="var(--muted-foreground)"
              dim={main.muted}
              level={(t, side) =>
                meterLevel("main", side, () => mainLevel(t + side * 0.035))
              }
              onChange={(volume) => setMain({ ...main, volume })}
            />
            <div className="flex">
              <MiniToggle
                label={main.muted ? "Unmute everything" : "Mute everything"}
                on={!main.muted}
                color="var(--muted-foreground)"
                onClick={() => setMain({ ...main, muted: !main.muted })}
              >
                {main.muted ? <VolumeX /> : <Volume2 />}
              </MiniToggle>
            </div>
          </>
        }
      >
        <div className="flex-1" />
        <IO
          of={MAIN.name}
          label="Output"
          value={main.output}
          options={[SYSTEM, ...world.outputs]}
          onChange={(output) => setMain({ ...main, output })}
        />
      </Strip>
    </>
  )

  const effects = (
    <div
      ref={rack}
      className="flex min-w-0 flex-1 gap-1.5 overflow-x-auto bg-well p-1.5"
    >
      {c.chain.map((plugin, i) => {
        const { type, on, values } = plugin
        const id = idOf(plugin)
        const isEq = type === "eq"
        return (
          <Device
            key={id}
            name={nameOf(plugin)}
            on={on}
            color={color}
            onToggle={(next) => update(id, { on: next })}
            onRemove={() => remove(plugin, i)}
            className={
              isEq
                ? "min-w-[22rem] flex-1"
                : cn(
                    "shrink-0",
                    type === "vst"
                      ? "w-44"
                      : (WIDTHS[PLUGINS[type].params.length] ?? "w-56")
                  )
            }
            drag={{
              active: dragging === id,
              onStart: () => setDragging(id),
              onEnter: () => {
                if (dragging && dragging !== id) reorder(dragging, i)
              },
              onEnd: () => setDragging(null),
            }}
            onNudge={(d) => reorder(id, i + d)}
            extra={
              isEq && (
                <Pick
                  label="Preset"
                  value={c.preset}
                  placeholder="Custom"
                  options={Object.keys(presets).map((x) => ({
                    id: x,
                    name: x,
                  }))}
                  onChange={(preset) =>
                    patch(c.id, { preset, bands: presets[preset]() })
                  }
                  className="w-28"
                />
              )
            }
          >
            {isEq ? (
              <EqEditor
                key={c.id}
                channel={c.id}
                bands={c.bands}
                onChange={(bands) => patch(c.id, { bands, preset: "" })}
              />
            ) : type === "vst" ? (
              <VstView id={id} status={world.plugins[id]} />
            ) : (
              <PluginView
                key={c.id}
                type={type}
                values={values}
                channel={c.id}
                onChange={(values) => update(id, { values })}
              />
            )}
          </Device>
        )
      })}
      <AddEffect
        missing={missing}
        vsts={vsts < MAX_VSTS}
        wide={!c.chain.some((x) => x.type === "eq")}
        onAdd={(type) => add(makePlugin(type))}
        onAddVst={(v: FoundVst) => add(makeVst(v.path, v.name))}
      />
    </div>
  )

  return <Split top={strips} bottom={effects} />
}
