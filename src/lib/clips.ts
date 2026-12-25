import { useCallback, useEffect, useMemo, useRef, useState } from "react"
import { Channel, convertFileSrc, invoke, isTauri } from "@tauri-apps/api/core"
import { listen } from "@tauri-apps/api/event"
import { toast } from "sonner"
import { initialClips, type Clip } from "@/lib/mock"
import type { Segment } from "@/lib/segments"

/** What the backend knows about a clip, see clips.rs. */
type Saved = {
  path: string
  title: string
  game: string
  length: number
  kills: number[]
  mixed: boolean
  time: number
  size: number
}

export type RecordingStatus = {
  game: string | null
  error: string | null
  /** When the recording to disk began, in milliseconds since 1970. */
  recording: number | null
  /** Hotkeys that another app already has. */
  taken: string[]
  /** Counter-Strike 2 has sent something. */
  cs2: boolean
}

const real = isTauri()

function day(time: Date) {
  const now = new Date()
  if (time.toDateString() === now.toDateString()) return "Today"
  now.setDate(now.getDate() - 1)
  if (time.toDateString() === now.toDateString()) return "Yesterday"
  return time.toLocaleDateString(undefined, {
    day: "numeric",
    month: "long",
    year: "numeric",
  })
}

function toClip(s: Saved): Clip {
  const time = new Date(s.time)
  return {
    id: s.path,
    path: s.path,
    src: convertFileSrc(s.path),
    title: s.title,
    game: s.game,
    length: s.length,
    kills: s.kills,
    mixed: s.mixed,
    day: day(time),
    time: time.toTimeString().slice(0, 5),
    size: s.size,
    hue: 0,
  }
}

/** Favorites are remembered by where the file is. */
const FAVORITES = "favorite-clips"
const keyOf = (c: Clip) => c.path ?? c.id
const loadFavorites = () =>
  new Set<string>(JSON.parse(localStorage.getItem(FAVORITES) ?? "[]"))

const failed = (e: unknown) => toast.error(String(e))

export function useClips(folder: string, onView: (id: string) => void) {
  const [clips, setClips] = useState<Clip[]>(real ? [] : initialClips)
  /** Deleted, but the files are still there for undo. */
  const leaving = useRef(new Set<string>())

  const [favorites, setFavorites] = useState(loadFavorites)
  useEffect(() => {
    localStorage.setItem(FAVORITES, JSON.stringify([...favorites]))
  }, [favorites])
  const favorite = (some: Clip[], on: boolean) =>
    setFavorites((old) => {
      const next = new Set(old)
      some.forEach((c) => (on ? next.add(keyOf(c)) : next.delete(keyOf(c))))
      return next
    })

  const reload = useCallback(async () => {
    if (!real) return
    const found = (await invoke<Saved[]>("clips_list")).map(toClip)
    // Ids stay, so an open editor doesn't close when a clip was renamed.
    setClips((all) => {
      const ids = new Map(all.map((c) => [c.path, c.id]))
      return found
        .map((c) => ({ ...c, id: ids.get(c.path) ?? c.id }))
        .filter((c) => !leaving.current.has(c.id))
    })
  }, [])

  useEffect(() => {
    void reload()
  }, [reload, folder])

  useEffect(() => {
    if (!real) return
    const off = ["Clip", "Recording"].map((what) =>
      listen<string>(`${what.toLowerCase()}-saved`, (e) => {
        void reload()
        toast.success(`${what} saved`, {
          action: { label: "View", onClick: () => onView(e.payload) },
        })
      })
    )
    return () => off.forEach((o) => void o.then((f) => f()))
  }, [reload, onView])

  const rename = async (clip: Clip, title: string) => {
    let next = { ...clip, title }
    if (clip.path)
      try {
        const saved = await invoke<Saved>("clips_rename", {
          path: clip.path,
          title,
        })
        // The id stays, so an open editor doesn't start over.
        next = { ...toClip(saved), id: clip.id }
        if (clip.favorite) {
          favorite([clip], false)
          favorite([next], true)
        }
      } catch (e) {
        failed(e)
        next = clip
      }
    setClips((all) => all.map((c) => (c.id === clip.id ? next : c)))
  }

  const remove = (gone: Clip[]) => {
    const order = new Map(clips.map((c, i) => [c.id, i]))
    const ids = new Set(gone.map((c) => c.id))
    ids.forEach((id) => leaving.current.add(id))
    setClips((all) => all.filter((c) => !ids.has(c.id)))
    const back = (some: Clip[]) => {
      some.forEach((c) => leaving.current.delete(c.id))
      setClips((all) => {
        const had = new Set(all.map((c) => c.id))
        // Newer ones that came since stay in front.
        return [...all, ...some.filter((c) => !had.has(c.id))].sort(
          (a, b) => (order.get(a.id) ?? -1) - (order.get(b.id) ?? -1)
        )
      })
    }
    // The files go once the chance to undo has passed.
    let settled = false
    const done = async () => {
      if (settled) return
      settled = true
      const stuck: Clip[] = []
      for (const c of gone)
        if (c.path)
          await invoke("clips_delete", { path: c.path }).then(
            () => {
              leaving.current.delete(c.id)
              // Another clip may get the same name.
              favorite([c], false)
            },
            () => stuck.push(c)
          )
      if (!stuck.length) return
      back(stuck)
      failed(
        stuck.length > 1
          ? `Could not delete ${stuck.length} clips`
          : `Could not delete ${stuck[0].title}`
      )
    }
    toast(
      `Deleted ${gone.length > 1 ? `${gone.length} clips` : gone[0].title}`,
      {
        action: {
          label: "Undo",
          onClick: () => {
            if (settled) return
            settled = true
            back(gone)
          },
        },
        onAutoClose: done,
        onDismiss: done,
      }
    )
  }

  const show = (clip: Clip) => {
    if (clip.path) invoke("clips_show", { path: clip.path }).catch(failed)
    else toast("Opens the folder in the real app")
  }

  /** Makes a new file of the kept parts and says where it is. `volumes` are 1
   * for unchanged, `limit` is in MB. */
  const exportClip = async (
    clip: Clip,
    parts: Segment[],
    volumes: number[],
    limit: number | null,
    onProgress: (p: number) => void
  ) => {
    try {
      const path = await invoke<string>("clips_export", {
        path: clip.path,
        parts: parts.map((s) => [s.start, s.end]),
        volumes,
        limit,
        to: new Channel<number>(onProgress),
      })
      toast.success("Exported", {
        action: {
          label: "Show",
          onClick: () => void invoke("clips_show", { path }).catch(failed),
        },
      })
      return path
    } catch (e) {
      failed(e)
      return null
    }
  }

  const marked = useMemo(
    () => clips.map((c) => ({ ...c, favorite: favorites.has(keyOf(c)) })),
    [clips, favorites]
  )
  return { clips: marked, rename, remove, favorite, show, exportClip }
}

/** For something that can be dropped on other apps as a file. */
export function dragOut(path: string | undefined) {
  let from: { x: number; y: number } | null = null
  return {
    onPointerDown: (e: React.PointerEvent) => {
      from = e.button === 0 ? { x: e.clientX, y: e.clientY } : null
    },
    onPointerMove: (e: React.PointerEvent) => {
      if (!from || e.buttons !== 1) return
      if (Math.hypot(e.clientX - from.x, e.clientY - from.y) < 6) return
      from = null
      if (real && path) invoke("clips_drag", { path }).catch(failed)
    },
  }
}

export const saveClip = () => {
  if (real) invoke("clips_save").catch(failed)
  else toast.success("Clip saved")
}

/** For the card that shows once a game is closed. It may have opened this
 * window, so what it wants is asked for as well. */
export function useWanted(onWanted: () => void) {
  useEffect(() => {
    if (!real) return
    const look = () =>
      void invoke<boolean>("clips_wanted").then((yes) => yes && onWanted())
    const off = listen("clips-wanted", look)
    void off.then(look)
    return () => void off.then((f) => f())
  }, [onWanted])
}

export function useRecording() {
  const [status, set] = useState<RecordingStatus>({
    game: real ? null : "Counter-Strike 2",
    error: null,
    recording: null,
    taken: [],
    cs2: false,
  })
  useEffect(() => {
    if (!real) return
    const off = listen<RecordingStatus>("clips-status", (e) => set(e.payload))
    void off.then(() => invoke<RecordingStatus>("clips_status")).then(set)
    return () => void off.then((f) => f())
  }, [])
  useEffect(() => {
    if (status.error) toast.error(`Recording stopped: ${status.error}`)
  }, [status.error])
  const taken = status.taken.join(" and ")
  useEffect(() => {
    if (taken)
      toast.error(`${taken} already in use`, {
        description: "Pick another hotkey in Settings",
      })
  }, [taken])
  /** Starts or stops recording to disk. */
  const record = () => {
    if (real) invoke("clips_record").catch(failed)
    else set((s) => ({ ...s, recording: s.recording ? null : Date.now() }))
  }
  return { ...status, record }
}
