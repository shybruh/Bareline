use super::{db_to_gain, pole, Effect, Frame};
use crate::settings::PARAMS;

/// tanh drive, averaged between samples so high notes don't alias.
#[derive(Default)]
pub struct Saturation {
    drive: f32,
    drive_now: f32,
    low: f32,
    high: f32,
    mix: f32,
    split: f32,
    last: [f64; 2],
    dark: [f32; 2],
}

fn ln_cosh(x: f64) -> f64 {
    let a = x.abs();
    a + (-2.0 * a).exp().ln_1p() - std::f64::consts::LN_2
}

impl Effect for Saturation {
    fn set(&mut self, p: &[f32; PARAMS]) {
        let [drive, tone, mix, ..] = *p;
        self.drive = db_to_gain(drive);
        // Tilts the driven sound by up to 9 dB either way around 1.2 kHz.
        let tilt = tone / 100.0 * 9.0;
        self.low = db_to_gain(-tilt);
        self.high = db_to_gain(tilt);
        self.mix = mix / 100.0;
        self.split = pole(1000.0 / (std::f32::consts::TAU * 1200.0));
    }

    fn process(&mut self, block: &mut [Frame]) {
        for f in block {
            self.drive_now += (self.drive - self.drive_now) * 0.002;
            for c in 0..2 {
                let x = (f[c] * self.drive_now) as f64;
                let step = x - self.last[c];
                let y = if step.abs() > 1e-4 {
                    (ln_cosh(x) - ln_cosh(self.last[c])) / step
                } else {
                    ((x + self.last[c]) / 2.0).tanh()
                } as f32;
                self.last[c] = x;
                self.dark[c] = y + (self.dark[c] - y) * self.split;
                let wet = self.dark[c] * self.low + (y - self.dark[c]) * self.high;
                f[c] += (wet - f[c]) * self.mix;
            }
        }
    }

    fn reset(&mut self) {
        self.last = [0.0; 2];
        self.dark = [0.0; 2];
        self.drive_now = self.drive;
    }
}
