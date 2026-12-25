import { Goal, Skull, type LucideProps } from "lucide-react"
import type { Clip } from "@/lib/mock"

/** Rocket League has goals where others have kills. */
const goals = (clip: Clip) => clip.game === "Rocket League"

export const killName = (clip: Clip) => (goals(clip) ? "goal" : "kill")

export function KillIcon({ of, ...props }: { of: Clip } & LucideProps) {
  return goals(of) ? <Goal {...props} /> : <Skull {...props} />
}
