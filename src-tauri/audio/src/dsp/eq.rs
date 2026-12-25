use super::{Frame, RATE};
use serde::{Deserialize, Serialize};
use std::f64::consts::TAU;

pub const MAX_BANDS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BandKind {
    Peak,
    Lowshelf,
    Highshelf,
    Lowcut,
    Highcut,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Band {
    pub kind: BandKind,
    pub freq: f32,
    pub gain: f32,
    pub q: f32,
    pub on: bool,
}

impl Band {
    pub const OFF: Band = Band { kind: BandKind::Peak, freq: 1000.0, gain: 0.0, q: 1.0, on: false };

    pub fn changes_sound(&self) -> bool {
        self.on && (self.gain != 0.0 || matches!(self.kind, BandKind::Lowcut | BandKind::Highcut))
    }
}

/// Stereo second-order filter. f64 keeps low, narrow bands clean.
#[derive(Clone, Copy, Default)]
pub struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    z: [[f64; 2]; 2],
}

impl Biquad {
    /// RBJ cookbook, the same formulas the UI draws in dsp.ts.
    pub fn set(&mut self, band: &Band) {
        let a = 10f64.powf(band.gain as f64 / 40.0);
        let w = TAU * band.freq as f64 / RATE as f64;
        let (sin, c) = w.sin_cos();
        let alpha = sin / (2.0 * band.q as f64);
        let s = 2.0 * a.sqrt() * alpha;
        let (n, d) = match band.kind {
            BandKind::Peak => ([1.0 + alpha * a, -2.0 * c, 1.0 - alpha * a], [1.0 + alpha / a, -2.0 * c, 1.0 - alpha / a]),
            BandKind::Lowshelf => (
                [a * (a + 1.0 - (a - 1.0) * c + s), 2.0 * a * (a - 1.0 - (a + 1.0) * c), a * (a + 1.0 - (a - 1.0) * c - s)],
                [a + 1.0 + (a - 1.0) * c + s, -2.0 * (a - 1.0 + (a + 1.0) * c), a + 1.0 + (a - 1.0) * c - s],
            ),
            BandKind::Highshelf => (
                [a * (a + 1.0 + (a - 1.0) * c + s), -2.0 * a * (a - 1.0 + (a + 1.0) * c), a * (a + 1.0 + (a - 1.0) * c - s)],
                [a + 1.0 - (a - 1.0) * c + s, 2.0 * (a - 1.0 - (a + 1.0) * c), a + 1.0 - (a - 1.0) * c - s],
            ),
            BandKind::Lowcut => ([(1.0 + c) / 2.0, -(1.0 + c), (1.0 + c) / 2.0], [1.0 + alpha, -2.0 * c, 1.0 - alpha]),
            BandKind::Highcut => ([(1.0 - c) / 2.0, 1.0 - c, (1.0 - c) / 2.0], [1.0 + alpha, -2.0 * c, 1.0 - alpha]),
        };
        self.b = n.map(|v| v / d[0]);
        self.a = [d[1] / d[0], d[2] / d[0]];
    }

    /// Passes only a band around `freq`, at unity in the middle.
    pub fn set_bandpass(&mut self, freq: f32, q: f32) {
        let (sin, c) = (TAU * freq as f64 / RATE as f64).sin_cos();
        let alpha = sin / (2.0 * q as f64);
        let d = 1.0 + alpha;
        self.b = [alpha / d, 0.0, -alpha / d];
        self.a = [-2.0 * c / d, (1.0 - alpha) / d];
    }

    #[inline]
    pub fn run(&mut self, f: Frame) -> Frame {
        let mut out = [0.0; 2];
        for ch in 0..2 {
            let x = f[ch] as f64;
            let z = &mut self.z[ch];
            let y = self.b[0] * x + z[0];
            z[0] = self.b[1] * x - self.a[0] * y + z[1];
            z[1] = self.b[2] * x - self.a[1] * y;
            out[ch] = y as f32;
        }
        out
    }

    pub fn reset(&mut self) {
        self.z = [[0.0; 2]; 2];
    }
}

struct Slot {
    target: Band,
    now: Band,
    filter: Biquad,
    settled: bool,
}

pub struct Eq {
    slots: [Slot; MAX_BANDS],
}

impl Default for Eq {
    fn default() -> Self {
        Self {
            slots: std::array::from_fn(|_| Slot { target: Band::OFF, now: Band::OFF, filter: Biquad::default(), settled: true }),
        }
    }
}

/// How often moving bands recompute their filter, in frames.
const STEP: usize = 32;

impl Eq {
    pub fn set(&mut self, bands: &[Band; MAX_BANDS]) {
        for (s, b) in self.slots.iter_mut().zip(bands) {
            if s.target == *b {
                continue;
            }
            // A new or different kind of band starts flat and moves into place.
            if !s.now.on || s.now.kind != b.kind {
                s.filter.reset();
                s.now = Band { gain: 0.0, on: true, ..*b };
            }
            s.target = *b;
            s.settled = false;
        }
    }

    pub fn reset(&mut self) {
        for s in &mut self.slots {
            s.filter.reset();
            s.now = s.target;
            s.filter.set(&s.now);
            s.settled = true;
        }
    }

    pub fn process(&mut self, block: &mut [Frame]) {
        for s in &mut self.slots {
            for part in block.chunks_mut(STEP) {
                if !s.settled {
                    s.glide();
                }
                if s.now.on {
                    for f in part {
                        *f = s.filter.run(*f);
                    }
                }
            }
        }
    }
}

impl Slot {
    /// One step towards the target, so dragging a band doesn't crackle.
    fn glide(&mut self) {
        let t = Band { gain: if self.target.on { self.target.gain } else { 0.0 }, ..self.target };
        let k = 0.12;
        let n = &mut self.now;
        n.gain += (t.gain - n.gain) * k;
        n.freq *= (t.freq / n.freq).powf(k);
        n.q *= (t.q / n.q).powf(k);
        let close = (t.gain - n.gain).abs() < 0.01 && (t.freq / n.freq - 1.0).abs() < 1e-3 && (t.q / n.q - 1.0).abs() < 1e-3;
        if close {
            *n = Band { on: self.target.on, ..t };
            self.settled = true;
        }
        self.filter.set(n);
    }
}
