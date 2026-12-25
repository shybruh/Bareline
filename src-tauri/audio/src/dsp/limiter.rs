use super::{db_to_gain, gain_to_db, pole, Effect, Frame};
use crate::settings::PARAMS;

/// 1.5 ms of warning before a peak arrives.
const AHEAD: usize = 72;

/// Never lets a sample past the ceiling.
pub struct Limiter {
    ceiling: f32,
    release: f32,
    delay: [Frame; AHEAD],
    /// The lowest gain that recent samples need. The output uses the average
    /// of it, which reaches the full cut exactly as the peak comes out.
    need: Lowest,
    low: [f32; AHEAD],
    sum: f64,
    at: usize,
    held: f32,
    gain: f32,
}

/// The lowest of the last `AHEAD` values, without going through all of them
/// each time. Keeps only those that can still become the lowest, in order.
struct Lowest {
    /// When it came, and what it was.
    kept: [(u32, f32); AHEAD],
    first: usize,
    len: usize,
    now: u32,
}

impl Default for Lowest {
    fn default() -> Self {
        Self { kept: [(0, 1.0); AHEAD], first: 0, len: 0, now: 0 }
    }
}

impl Lowest {
    fn push(&mut self, v: f32) -> f32 {
        self.now = self.now.wrapping_add(1);
        if self.len > 0 && self.now.wrapping_sub(self.kept[self.first].0) >= AHEAD as u32 {
            self.first = (self.first + 1) % AHEAD;
            self.len -= 1;
        }
        while self.len > 0 && self.kept[(self.first + self.len - 1) % AHEAD].1 >= v {
            self.len -= 1;
        }
        self.kept[(self.first + self.len) % AHEAD] = (self.now, v);
        self.len += 1;
        self.kept[self.first].1
    }
}

impl Default for Limiter {
    fn default() -> Self {
        Self {
            ceiling: 1.0,
            release: 0.0,
            delay: [[0.0; 2]; AHEAD],
            need: Lowest::default(),
            low: [1.0; AHEAD],
            sum: AHEAD as f64,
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
            let lowest = self.need.push(if top > self.ceiling { self.ceiling / top } else { 1.0 });
            self.held = lowest.min(1.0 + (self.held - 1.0) * self.release);
            let old = std::mem::replace(&mut self.low[self.at], self.held);
            self.sum += self.held as f64 - old as f64;
            let out = std::mem::replace(&mut self.delay[self.at], *f);
            self.at = (self.at + 1) % AHEAD;
            self.gain = (self.sum / AHEAD as f64) as f32;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_lowest() {
        let (mut l, mut seed, mut all) = (Lowest { now: u32::MAX - 500, ..Default::default() }, 1u32, Vec::new());
        for i in 0..5000 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            // Some stretches repeat the same value, some only fall or rise.
            all.push(match i / 500 % 4 {
                0 => 1.0,
                1 => 1.0 - (i % 500) as f32 / 500.0,
                2 => (i % 500) as f32 / 500.0,
                _ => (seed >> 16) as f32 / 65536.0,
            });
            let want = all.iter().rev().take(AHEAD).fold(1.0f32, |m, v| m.min(*v));
            assert_eq!(l.push(all[i]), want, "at {i}");
        }
    }
}
