//! A British-style microphone preamp: a soft, slightly lopsided curve that
//! bends more the harder it is driven. The level stays the same, as if the
//! output were turned down to match.

use super::{db_to_gain, Effect, Frame, RATE};
use crate::settings::PARAMS;
use std::f64::consts::PI;

/// How early it starts to bend.
const BEND: f64 = 0.025;
/// Pushes the curve off centre, which adds the warm second harmonic.
const LEAN: f64 = 1.6;

/// The curve is asinh(BEND * u) / BEND. This is its integral.
fn area(u: f64) -> f64 {
    let b = BEND * u;
    (b * b.asinh() - (1.0 + b * b).sqrt()) / (BEND * BEND)
}
fn curve(u: f64) -> f64 {
    (BEND * u).asinh() / BEND
}

#[derive(Clone, Copy, Default)]
struct Side {
    last: f64,
    /// Second-order low cut at 11 Hz, like the transformer at the input.
    cut: [f64; 2],
    /// First-order high roll-off.
    top: f64,
}

pub struct Preamp {
    drive: f64,
    drive_now: f64,
    gain: f32,
    gain_now: f32,
    sides: [Side; 2],
    cut: [f64; 3],
    top: f64,
}

impl Default for Preamp {
    fn default() -> Self {
        let g = (PI * 11.0 / RATE as f64).tan();
        let k = std::f64::consts::SQRT_2;
        let a = 1.0 / (1.0 + g * (g + k));
        // tan(pi * corner / rate) of the roll-off, 1.3 dB down at 20 kHz.
        let t = 6.08;
        Self {
            drive: 10.0,
            drive_now: 10.0,
            gain: 1.0,
            gain_now: 1.0,
            sides: Default::default(),
            cut: [a, g * a, k],
            top: t / (1.0 + t),
        }
    }
}

impl Effect for Preamp {
    fn set(&mut self, p: &[f32; PARAMS]) {
        self.drive = db_to_gain(p[0]) as f64;
        self.gain = db_to_gain(p[1]);
    }

    fn process(&mut self, block: &mut [Frame]) {
        let g = self.cut[1] / self.cut[0];
        for f in block {
            self.drive_now += (self.drive - self.drive_now) * 0.002;
            self.gain_now += (self.gain - self.gain_now) * 0.002;
            for (x, s) in f.iter_mut().zip(&mut self.sides) {
                let u = *x as f64 * self.drive_now + LEAN;
                // Averages the curve between samples so high notes don't alias.
                let step = u - s.last;
                let mid = (u + s.last) / 2.0;
                let bent = if step.abs() > 1e-3 { (area(u) - area(s.last)) / step } else { curve(mid) };
                // Averaging also dulls the top, so give that back.
                let slope = 1.0 / (1.0 + (BEND * mid).powi(2)).sqrt();
                let y = (bent + step / 2.0 * slope) / self.drive_now;
                s.last = u;

                let v3 = y - s.cut[1];
                let v1 = self.cut[0] * s.cut[0] + self.cut[1] * v3;
                let v2 = s.cut[1] + g * v1;
                s.cut = [2.0 * v1 - s.cut[0], 2.0 * v2 - s.cut[1]];
                let y = y - self.cut[2] * v1 - v2;

                let v = (y - s.top) * self.top;
                let y = v + s.top;
                s.top = y + v;
                *x = y as f32 * self.gain_now;
            }
        }
    }

    fn reset(&mut self) {
        self.drive_now = self.drive;
        self.gain_now = self.gain;
        // Resting position, or it would thump when switched on.
        self.sides = [Side { last: LEAN, cut: [0.0, curve(LEAN) / self.drive], top: 0.0 }; 2];
    }
}
