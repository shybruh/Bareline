use super::{pole, Effect, Frame, RATE};
use crate::settings::PARAMS;

const LINES: usize = 8;
const LONGEST: usize = 8192;
/// Delay lengths in ms at full size. Chosen not to line up with each other.
const SPREAD: [f32; LINES] = [41.3, 52.9, 61.7, 73.1, 83.9, 97.3, 109.7, 127.1];

/// Eight delays feeding each other.
pub struct Reverb {
    lines: Vec<[f32; LINES]>,
    at: usize,
    len: [f32; LINES],
    len_now: [f32; LINES],
    feed: [f32; LINES],
    soft: [f32; LINES],
    damp: f32,
    mix: f32,
    mix_now: f32,
    level: f32,
}

impl Default for Reverb {
    fn default() -> Self {
        Self {
            lines: vec![[0.0; LINES]; LONGEST],
            at: 0,
            len: [1.0; LINES],
            len_now: [1.0; LINES],
            feed: [0.0; LINES],
            soft: [0.0; LINES],
            damp: 0.0,
            mix: 0.0,
            mix_now: 0.0,
            level: 0.0,
        }
    }
}

impl Effect for Reverb {
    fn set(&mut self, p: &[f32; PARAMS]) {
        let [size, decay, mix, ..] = *p;
        let scale = 0.2 + 0.8 * (size / 100.0).clamp(0.0, 1.0);
        let mut kept = 0.0;
        for i in 0..LINES {
            let s = SPREAD[i] * 0.001 * scale;
            self.len[i] = (s * RATE).round();
            self.feed[i] = 10f32.powf(-3.0 * s / decay.max(0.05));
            kept += self.feed[i] * self.feed[i] / LINES as f32;
        }
        // Keeps the wet level steady however long the tail is.
        self.level = ((1.0 - kept) * 2.0).sqrt();
        self.damp = pole(1000.0 / (std::f32::consts::TAU * 6500.0));
        self.mix = (mix / 100.0).clamp(0.0, 1.0);
    }

    fn process(&mut self, block: &mut [Frame]) {
        for f in block {
            let mut v = [0.0; LINES];
            for i in 0..LINES {
                // Glides when the size changes instead of jumping.
                self.len_now[i] += (self.len[i] - self.len_now[i]) * 0.0003;
                let whole = self.len_now[i] as usize;
                let part = self.len_now[i] - whole as f32;
                let a = self.lines[(self.at + LONGEST - whole) % LONGEST][i];
                let b = self.lines[(self.at + LONGEST - whole - 1) % LONGEST][i];
                let x = a + (b - a) * part;
                self.soft[i] = x + (self.soft[i] - x) * self.damp;
                v[i] = self.soft[i] * self.feed[i];
            }
            let mean = v.iter().sum::<f32>() * 2.0 / LINES as f32;
            let slot = &mut self.lines[self.at];
            for i in 0..LINES {
                slot[i] = v[i] - mean + f[i % 2] * if i & 2 == 0 { 0.5 } else { -0.5 };
            }
            self.at = (self.at + 1) % LONGEST;
            let wet = [v[0] - v[2] + v[4] - v[6], v[1] - v[3] + v[5] - v[7]];
            self.mix_now += (self.mix - self.mix_now) * 0.002;
            for c in 0..2 {
                f[c] += (wet[c] * self.level - f[c]) * self.mix_now;
            }
        }
    }

    fn reset(&mut self) {
        self.lines.fill([0.0; LINES]);
        self.soft = [0.0; LINES];
        self.len_now = self.len;
        self.mix_now = self.mix;
    }
}
