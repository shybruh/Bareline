import type { ComponentPropsWithoutRef } from "react"
import { Goal } from "lucide-react"
import type { Clip } from "@/lib/mock"

/** Rocket League has goals where others have kills. */
const goals = (clip: Clip) => clip.game === "Rocket League"

export const killName = (clip: Clip) => (goals(clip) ? "goal" : "kill")

type IconProps = ComponentPropsWithoutRef<"svg">

/** The head, with the eyes and nose cut out of it. */
const SKULL = [
  "M12 1.5C7.2 1.5 4 4.7 4 9.2c0 2.4.5 4 1.2 5.3.4.7.6 1.3.7 2l.5 2.2c.2.7.6 1.2 1.2 1.6l2.6 1.7c.6.4 1.1.5 1.8.5s1.2-.1 1.8-.5l2.6-1.7c.6-.4 1-.9 1.2-1.6l.5-2.2c.1-.7.3-1.3.7-2 .7-1.3 1.2-2.9 1.2-5.3 0-4.5-3.2-7.7-8-7.7Z",
  "M5.6 8.4l5 2.5c.2 2.1-.8 3.3-2.5 3.3-1.8 0-2.8-2-2.5-5.8Z",
  "M18.4 8.4l-5 2.5c-.2 2.1.8 3.3 2.5 3.3 1.8 0 2.8-2 2.5-5.8Z",
  "M12 13.3l1.8 3h-3.6Z",
].join("")

function Skull(props: IconProps) {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="currentColor"
      role={props["aria-label"] ? "img" : undefined}
      aria-hidden={props["aria-label"] ? undefined : true}
      {...props}
    >
      <path fillRule="evenodd" d={SKULL} />
    </svg>
  )
}

export function KillIcon({ of, ...props }: { of: Clip } & IconProps) {
  return goals(of) ? <Goal {...props} /> : <Skull {...props} />
}
