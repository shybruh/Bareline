//! Every sound device runs on its own clock, and no two agree exactly. `Rate`
//! reads from a queue slightly faster or slower to keep it from running dry
//! or filling up.

use crate::dsp::Frame;
use rtrb::Consumer;
use std::sync::OnceLock;

const TAPS: usize = 32;
const PHASES: usize = 128;
/// How far behind the queue may fall before we skip ahead, in frames.
const SLACK: usize = 2400;

type Table = [[f32; TAPS]; PHASES + 1];

/// Windowed sinc, one row per position between two samples.
fn table() -> &'static Table {
    static TABLE: OnceLock<Box<Table>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut t = Box::new([[0.0; TAPS]; PHASES + 1]);
        for (p, row) in t.iter_mut().enumerate() {
            let mut sum = 0.0;
            for (i, tap) in row.iter_mut().enumerate() {
                let x = i as f64 - (TAPS / 2 - 1) as f64 - p as f64 / PHASES as f64;
                let sinc = if x == 0.0 { 1.0 } else { (std::f64::consts::PI * x * 0.95).sin() / (std::f64::consts::PI * x * 0.95) };
                let w = x / (TAPS / 2) as f64;
                let window = if w.abs() < 1.0 { 0.42 + 0.5 * (std::f64::consts::PI * w).cos() + 0.08 * (2.0 * std::f64::consts::PI * w).cos() } else { 0.0 };
                *tap = (sinc * window) as f32;
                sum += *tap;
            }
            row.iter_mut().for_each(|t| *t /= sum);
        }
        t
    })
}

pub struct Rate {
    rx: Consumer<Frame>,
    /// Frames we like to have waiting. More is safer, less is quicker.
    target: usize,
    primed: bool,
    fill: f32,
    step: f64,
    at: f64,
    /// Written twice, so the filter always sees one unbroken stretch.
    past: [Frame; TAPS * 2],
    pos: usize,
    last: Frame,
    /// How many of the newest frames were silent.
    silent: usize,
    pub gaps: u32,
}

impl Rate {
    pub fn new(rx: Consumer<Frame>, target: usize) -> Self {
        table();
        Self {
            rx,
            target,
            primed: false,
            fill: target as f32,
            step: 1.0,
            at: 0.0,
            past: [[0.0; 2]; TAPS * 2],
            pos: 0,
            last: [0.0; 2],
            silent: TAPS,
            gaps: 0,
        }
    }

    fn push(&mut self, f: Frame) {
        self.past[self.pos] = f;
        self.past[self.pos + TAPS] = f;
        self.pos = (self.pos + 1) % TAPS;
        self.last = f;
        self.silent = if f == [0.0; 2] { self.silent + 1 } else { 0 };
    }

    /// Adds the next stretch of sound to `out`. True if there was any.
    pub fn add_to(&mut self, out: &mut [Frame]) -> bool {
        let waiting = self.rx.slots();
        if !self.primed {
            if waiting < self.target {
                return false;
            }
            self.primed = true;
            self.fill = self.target as f32;
        }
        if waiting > self.target + SLACK {
            if let Ok(old) = self.rx.read_chunk(waiting - self.target) {
                old.commit_all();
            }
            self.fill = self.target as f32;
        }
        self.fill += (waiting.min(self.target + SLACK) as f32 - self.fill) * (out.len() as f32 / 48_000.0).min(1.0);
        let off = self.fill - self.target as f32;
        self.step = 1.0 + (off as f64 * 3e-6).clamp(-0.003, 0.003);

        let table = table();
        for o in out {
            while self.at >= 1.0 {
                self.at -= 1.0;
                match self.rx.pop() {
                    Ok(f) => self.push(f),
                    Err(_) => {
                        if self.primed {
                            self.primed = false;
                            self.gaps += 1;
                        }
                        // Let the last sample die away instead of cutting off.
                        self.push(self.last.map(|s| s * 0.95));
                    }
                }
            }
            if self.silent >= TAPS {
                self.at += self.step;
                continue;
            }
            let p = self.at as f32 * PHASES as f32;
            // Just below 1 rounds up to 1, which is one row too far.
            let row = (p as usize).min(PHASES - 1);
            let part = p - row as f32;
            let past = &self.past[self.pos..self.pos + TAPS];
            let (a, b) = (&table[row], &table[row + 1]);
            let mut sum = [0.0f32; 2];
            for i in 0..TAPS {
                let k = a[i] + (b[i] - a[i]) * part;
                sum[0] += past[i][0] * k;
                sum[1] += past[i][1] * k;
            }
            o[0] += sum[0];
            o[1] += sum[1];
            self.at += self.step;
        }
        true
    }
}

const WIDE: usize = 64;

/// Converts between two known rates that share one clock.
pub struct Convert {
    table: Box<[[f32; WIDE]; PHASES + 1]>,
    past: [Frame; WIDE * 2],
    pos: usize,
    at: f64,
    step: f64,
}

impl Convert {
    pub fn new(from: f64, to: f64) -> Self {
        use std::f64::consts::PI;
        let cut = (to / from).min(1.0) * 0.93;
        let mut table = Box::new([[0.0; WIDE]; PHASES + 1]);
        for (p, row) in table.iter_mut().enumerate() {
            let mut sum = 0.0;
            for (i, tap) in row.iter_mut().enumerate() {
                let x = i as f64 - (WIDE / 2 - 1) as f64 - p as f64 / PHASES as f64;
                let sinc = if x == 0.0 { 1.0 } else { (PI * x * cut).sin() / (PI * x * cut) };
                let w = x / (WIDE / 2) as f64;
                let window = if w.abs() < 1.0 { 0.42 + 0.5 * (PI * w).cos() + 0.08 * (2.0 * PI * w).cos() } else { 0.0 };
                *tap = (sinc * window) as f32;
                sum += *tap;
            }
            row.iter_mut().for_each(|t| *t /= sum);
        }
        Self { table, past: [[0.0; 2]; WIDE * 2], pos: 0, at: 0.0, step: from / to }
    }

    /// Takes one frame in and hands out however many that makes.
    #[inline]
    pub fn push(&mut self, f: Frame, mut out: impl FnMut(Frame)) {
        self.past[self.pos] = f;
        self.past[self.pos + WIDE] = f;
        self.pos = (self.pos + 1) % WIDE;
        while self.at < 1.0 {
            let p = self.at as f32 * PHASES as f32;
            let row = (p as usize).min(PHASES - 1);
            let part = p - row as f32;
            let past = &self.past[self.pos..self.pos + WIDE];
            let mut sum = [0.0f32; 2];
            for ((f, a), b) in past.iter().zip(&self.table[row]).zip(&self.table[row + 1]) {
                let k = a + (b - a) * part;
                sum[0] += f[0] * k;
                sum[1] += f[1] * k;
            }
            out(sum);
            self.at += self.step;
        }
        self.at -= 1.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    /// A source running 200 ppm fast, delivered in 10 ms packets.
    #[test]
    fn keeps_up_with_another_clock() {
        for ppm in [-200.0, 200.0] {
            let (mut tx, rx) = rtrb::RingBuffer::new(9600);
            let mut rate = Rate::new(rx, 960);
            let (mut sent, mut out) = (0u64, Vec::new());
            for i in 0..6000 {
                let due = (i as f64 * 480.0 * (1.0 + ppm * 1e-6)) as u64 / 480 * 480;
                while sent < due {
                    let s = (TAU * (sent as f64 * 1000.0 / 48_000.0).fract()).sin() as f32 * 0.5;
                    tx.push([s, -s]).unwrap();
                    sent += 1;
                }
                let mut block = [[0.0; 2]; 480];
                rate.add_to(&mut block);
                if i >= 5900 {
                    out.extend(block);
                }
            }
            assert_eq!(rate.gaps, 0);
            assert!((rate.fill - 960.0).abs() < 400.0, "{}", rate.fill);
            // Clean sine: each sample follows from the two before it.
            let f = 1000.0 * (1.0 + ppm * 1e-6);
            let k = 2.0 * (TAU * f / 48_000.0).cos();
            let worst = out.windows(3).map(|w| (w[2][0] as f64 - k * w[1][0] as f64 + w[0][0] as f64).abs()).fold(0.0, f64::max);
            assert!(worst < 2e-4, "{worst}");
        }
    }

    #[test]
    fn survives_landing_right_before_a_sample() {
        for step in [1.0, 0.997, 1.003] {
            let (mut tx, rx) = rtrb::RingBuffer::new(9600);
            let mut rate = Rate::new(rx, 960);
            for _ in 0..2000 {
                tx.push([0.5; 2]).unwrap();
            }
            for at in [1.0 - 1e-9, 1.0 - 1e-12, 1.0 - f64::EPSILON] {
                rate.step = step;
                rate.at = at;
                let mut out = [[0.0; 2]; 64];
                assert!(rate.add_to(&mut out));
                assert!(out[63][0].is_finite() && (out[63][0] - 0.5).abs() < 1e-3);
            }
        }
    }

    #[test]
    fn recovers_from_gaps_and_floods() {
        let (mut tx, rx) = rtrb::RingBuffer::new(9600);
        let mut rate = Rate::new(rx, 960);
        let mut block = [[0.0; 2]; 480];
        assert!(!rate.add_to(&mut block));
        for _ in 0..1000 {
            tx.push([0.5; 2]).unwrap();
        }
        for _ in 0..4 {
            block = [[0.0; 2]; 480];
            rate.add_to(&mut block);
        }
        assert_eq!(rate.gaps, 1);
        assert!(!rate.add_to(&mut block));
        while tx.push([0.5; 2]).is_ok() {}
        assert!(rate.add_to(&mut block));
        assert!(rate.rx.slots() < 960);
    }
}
