use super::{Effect, Frame, RATE};
use crate::settings::PARAMS;
use realfft::num_complex::Complex32;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};
use std::f32::consts::{PI, TAU};
use std::sync::Arc;

const N: usize = 2048;
const HOP: usize = N / 4;
const BINS: usize = N / 2 + 1;
/// Lifter length: keeps the shape of the mouth, drops the notes of the voice.
const LIFTER: usize = (RATE / 500.0) as usize;

/// Phase vocoder that shifts notes and voice shape separately. One mono voice
/// in, 43 ms late.
pub struct Pitch {
    shift: f32,
    formant: f32,
    fwd: Arc<dyn RealToComplex<f32>>,
    inv: Arc<dyn ComplexToReal<f32>>,
    window: Vec<f32>,
    input: Vec<f32>,
    output: Vec<f32>,
    ready: [f32; HOP],
    time: Vec<f32>,
    spec: Vec<Complex32>,
    scratch: Vec<Complex32>,
    shape: Vec<f32>,
    phase_in: Vec<f32>,
    phase_out: Vec<f32>,
    mag: Vec<f32>,
    freq: Vec<f32>,
    new_mag: Vec<f32>,
    new_freq: Vec<f32>,
    at: usize,
}

impl Default for Pitch {
    fn default() -> Self {
        let mut plan = RealFftPlanner::new();
        let (fwd, inv) = (plan.plan_fft_forward(N), plan.plan_fft_inverse(N));
        let scratch = fwd.get_scratch_len().max(inv.get_scratch_len());
        Self {
            shift: 1.0,
            formant: 1.0,
            fwd,
            inv,
            window: (0..N).map(|i| 0.5 - 0.5 * (TAU * i as f32 / N as f32).cos()).collect(),
            input: vec![0.0; N],
            output: vec![0.0; N],
            ready: [0.0; HOP],
            time: vec![0.0; N],
            spec: vec![Complex32::default(); BINS],
            scratch: vec![Complex32::default(); scratch],
            shape: vec![0.0; BINS],
            phase_in: vec![0.0; BINS],
            phase_out: vec![0.0; BINS],
            mag: vec![0.0; BINS],
            freq: vec![0.0; BINS],
            new_mag: vec![0.0; BINS],
            new_freq: vec![0.0; BINS],
            at: 0,
        }
    }
}

fn wrap(p: f32) -> f32 {
    p - TAU * (p / TAU).round()
}

impl Pitch {
    fn hop(&mut self) {
        for i in 0..N {
            self.time[i] = self.input[i] * self.window[i];
        }
        let _ = self.fwd.process_with_scratch(&mut self.time, &mut self.spec, &mut self.scratch);

        // How far a bin's own frequency turns in one hop.
        let turn = TAU * HOP as f32 / N as f32;
        for k in 0..BINS {
            let (mag, phase) = self.spec[k].to_polar();
            let drift = wrap(phase - self.phase_in[k] - k as f32 * turn);
            self.phase_in[k] = phase;
            self.mag[k] = mag;
            self.freq[k] = k as f32 + drift / turn;
        }
        self.envelope();

        self.new_mag.fill(0.0);
        self.new_freq.fill(0.0);
        for k in 0..BINS {
            let to = (k as f32 * self.shift).round() as usize;
            if to >= BINS {
                break;
            }
            let flat = self.mag[k] / self.shape[k];
            if flat > self.new_mag[to] {
                self.new_freq[to] = self.freq[k] * self.shift;
            }
            self.new_mag[to] += flat;
        }
        for k in 0..BINS {
            self.phase_out[k] = wrap(self.phase_out[k] + self.new_freq[k] * turn);
            let from = k as f32 / self.formant;
            let shape = match from as usize {
                i if i + 1 < BINS => self.shape[i] + (self.shape[i + 1] - self.shape[i]) * from.fract(),
                _ => 0.0,
            };
            self.spec[k] = Complex32::from_polar(self.new_mag[k] * shape, self.phase_out[k]);
        }
        self.to_time();
        self.output.copy_within(HOP.., 0);
        self.output[N - HOP..].fill(0.0);
        // Hann twice at 4x overlap adds up to 1.5.
        let scale = 1.0 / (1.5 * N as f32);
        for i in 0..N {
            self.output[i] += self.time[i] * self.window[i] * scale;
        }
        self.ready.copy_from_slice(&self.output[..HOP]);
    }

    fn to_time(&mut self) {
        // The inverse wants these to be real.
        self.spec[0].im = 0.0;
        self.spec[BINS - 1].im = 0.0;
        let _ = self.inv.process_with_scratch(&mut self.spec, &mut self.time, &mut self.scratch);
    }

    /// Smooth outline of the spectrum, found through its cepstrum.
    fn envelope(&mut self) {
        for k in 0..BINS {
            self.spec[k] = Complex32::new(self.mag[k].max(1e-6).ln(), 0.0);
        }
        self.to_time();
        for i in 0..N {
            let q = i.min(N - i);
            let keep = if q < LIFTER { 0.5 + 0.5 * (PI * q as f32 / LIFTER as f32).cos() } else { 0.0 };
            self.time[i] *= keep / N as f32;
        }
        let _ = self.fwd.process_with_scratch(&mut self.time, &mut self.spec, &mut self.scratch);
        for k in 0..BINS {
            self.shape[k] = self.spec[k].re.exp();
        }
    }
}

impl Effect for Pitch {
    fn set(&mut self, p: &[f32; PARAMS]) {
        let ratio = |semitones: f32| 2f32.powf(semitones.clamp(-12.0, 12.0) / 12.0);
        self.shift = ratio(p[0]);
        self.formant = ratio(p[1]);
    }

    fn process(&mut self, block: &mut [Frame]) {
        for f in block {
            self.input[N - HOP + self.at] = (f[0] + f[1]) / 2.0;
            *f = [self.ready[self.at]; 2];
            self.at += 1;
            if self.at == HOP {
                self.at = 0;
                self.hop();
                self.input.copy_within(HOP.., 0);
            }
        }
    }

    fn reset(&mut self) {
        self.input.fill(0.0);
        self.output.fill(0.0);
        self.ready.fill(0.0);
        self.phase_in.fill(0.0);
        self.phase_out.fill(0.0);
        self.at = 0;
    }
}
