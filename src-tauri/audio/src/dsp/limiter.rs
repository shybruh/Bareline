use super::{db_to_gain, gain_to_db, pole, Effect, Frame};
use crate::settings::PARAMS;

/// 1.5 ms of warning before a peak arrives.
const AHEAD: usize = 72;

/// Never lets a sample past the ceiling.
pub struct Limiter {
    ceiling: f32,
    release: f32,
    delay: [Frame; AHEAD],
    /// Gain each recent sample needs. The output uses the average of the
    /// lowest ones, which reaches the full cut exactly as the peak comes out.
    need: [f32; AHEAD],
    low: [f32; AHEAD],
    at: usize,
    held: f32,
    gain: f32,
}

impl Default for Limiter {
    fn default() -> Self {
        Self {
            ceiling: 1.0,
            release: 0.0,
            delay: [[0.0; 2]; AHEAD],
            need: [1.0; AHEAD],
            low: [1.0; AHEAD],
            at: 0,
            held: 1.0,
            gain: 1.0,
        }
    }
}

impl Effect for Limiter {
    fn set(&mut self, p: &[f32; PARAMS]) {
        self.ceiling = db_to_gain(p[0].min(0.0));
        self.release = pole(p[1] / 2.0);
    }

    fn process(&mut self, block: &mut [Frame]) {
        for f in block {
            let top = f[0].abs().max(f[1].abs());
            self.need[self.at] = if top > self.ceiling { self.ceiling / top } else { 1.0 };
            let lowest = self.need.iter().fold(1.0f32, |m, v| m.min(*v));
            self.held = lowest.min(1.0 + (self.held - 1.0) * self.release);
            self.low[self.at] = self.held;
            let out = std::mem::replace(&mut self.delay[self.at], *f);
            self.at = (self.at + 1) % AHEAD;
            self.gain = self.low.iter().sum::<f32>() / AHEAD as f32;
            // Rounding, or a ceiling that just moved, can leave a hair over.
            *f = out.map(|s| (s * self.gain).clamp(-self.ceiling, self.ceiling));
        }
    }

    fn reset(&mut self) {
        *self = Self { ceiling: self.ceiling, release: self.release, ..Default::default() };
    }

    fn gain_db(&self) -> f32 {
        gain_to_db(self.gain)
    }
}
