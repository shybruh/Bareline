// Response maths for drawing curves. The real processing will live in Rust.

export type BandType = "peak" | "lowshelf" | "highshelf" | "lowcut" | "highcut"

export type Band = {
  id: number
  type: BandType
  freq: number
  gain: number
  q: number
  on: boolean
}

export const FMIN = 20
export const FMAX = 20000
const RATE = 48000

export const hasGain = (t: BandType) => t !== "lowcut" && t !== "highcut"

export const clamp = (v: number, lo: number, hi: number) =>
  Math.min(hi, Math.max(lo, v))

/** RBJ cookbook biquad magnitude in dB. */
export function bandDb(b: Band, f: number): number {
  if (!b.on) return 0
  const A = Math.pow(10, b.gain / 40)
  const w0 = (2 * Math.PI * b.freq) / RATE
  const c = Math.cos(w0)
  const alpha = Math.sin(w0) / (2 * b.q)
  const s = 2 * Math.sqrt(A) * alpha
  let n: number[], d: number[]
  switch (b.type) {
    case "peak":
      n = [1 + alpha * A, -2 * c, 1 - alpha * A]
      d = [1 + alpha / A, -2 * c, 1 - alpha / A]
      break
    case "lowshelf":
      n = [
        A * (A + 1 - (A - 1) * c + s),
        2 * A * (A - 1 - (A + 1) * c),
        A * (A + 1 - (A - 1) * c - s),
      ]
      d = [
        A + 1 + (A - 1) * c + s,
        -2 * (A - 1 + (A + 1) * c),
        A + 1 + (A - 1) * c - s,
      ]
      break
    case "highshelf":
      n = [
        A * (A + 1 + (A - 1) * c + s),
        -2 * A * (A - 1 + (A + 1) * c),
        A * (A + 1 + (A - 1) * c - s),
      ]
      d = [
        A + 1 - (A - 1) * c + s,
        2 * (A - 1 - (A + 1) * c),
        A + 1 - (A - 1) * c - s,
      ]
      break
    case "lowcut":
      n = [(1 + c) / 2, -(1 + c), (1 + c) / 2]
      d = [1 + alpha, -2 * c, 1 - alpha]
      break
    case "highcut":
      n = [(1 - c) / 2, 1 - c, (1 - c) / 2]
      d = [1 + alpha, -2 * c, 1 - alpha]
      break
  }
  const w = (2 * Math.PI * f) / RATE
  const mag2 = (k: number[]) => {
    const re = k[0] + k[1] * Math.cos(w) + k[2] * Math.cos(2 * w)
    const im = k[1] * Math.sin(w) + k[2] * Math.sin(2 * w)
    return re * re + im * im
  }
  return 10 * Math.log10(Math.max(1e-12, mag2(n) / mag2(d)))
}

export const fmtHz = (f: number) =>
  f >= 1000
    ? `${(f / 1000).toFixed(f >= 10000 ? 1 : 2)} kHz`
    : `${Math.round(f)} Hz`

export const fmtDb = (v: number) => `${v > 0 ? "+" : ""}${v.toFixed(1)} dB`
