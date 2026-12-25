//! Turns what the audio thread measured into numbers for the screen.

use crate::dsp::RATE;
use crate::hub::Remote;
use crate::link::{Shared, SCOPE};
use crate::mixer::{Meters, Scope, SCOPES};
use crate::settings::{CHANNELS, FX, MIC};
use realfft::num_complex::Complex32;
use realfft::{RealFftPlanner, RealToComplex};
use rtrb::Consumer;
use std::sync::atomic::Ordering::{Acquire, Relaxed};
use std::sync::Arc;

const N: usize = 4096;
/// Points per spectrum, evenly spread from 20 Hz to 20 kHz by ear.
pub const POINTS: usize = 96;

/// Peaks, effect inputs, effect gains in dB, then the spectra (0 to 1).
pub const FRAME: usize = (CHANNELS + 1) * 2 + FX * 2 + SCOPES * POINTS;

pub struct Monitor {
    meters: Arc<Meters>,
    scopes: Vec<Consumer<f32>>,
    recent: Vec<Vec<f32>>,
    quiet: [u32; SCOPES],
    fft: Arc<dyn RealToComplex<f32>>,
    remote: Remote,
    seen: [u32; SCOPES],
    window: Vec<f32>,
    time: Vec<f32>,
    spec: Vec<Complex32>,
}

impl Monitor {
    pub(crate) fn new(meters: Arc<Meters>, scopes: Vec<Consumer<f32>>, remote: Remote) -> Self {
        let fft = RealFftPlanner::new().plan_fft_forward(N);
        Self {
            meters,
            remote,
            seen: [0; SCOPES],
            scopes,
            recent: vec![vec![0.0; N]; SCOPES],
            quiet: [u32::MAX; SCOPES],
            spec: fft.make_output_vec(),
            fft,
            window: (0..N).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / N as f32).cos()).collect(),
            time: vec![0.0; N],
        }
    }

    pub fn frame(&mut self) -> Vec<f32> {
        let mut out = Vec::with_capacity(FRAME);
        for at in 0..=CHANNELS {
            for side in 0..2 {
                out.push(self.meters.take_peak(at, side));
            }
        }
        // The mic's effects may be running inside Windows instead of here.
        let far = Some(self.meters.watched.load(Relaxed) == MIC).filter(|m| *m).and_then(|_| self.remote.lock().unwrap().clone());
        let far = far.as_deref().map(|l| l.shared());
        match far {
            Some(m) => {
                out.extend(m.fx_in.iter().map(|v| f32::from_bits(v.swap(0, Relaxed))));
                out.extend(m.fx_gain.iter().map(|v| f32::from_bits(v.load(Relaxed))));
            }
            None => {
                out.extend((0..FX).map(|fx| self.meters.take_fx_input(fx)));
                out.extend((0..FX).map(|fx| self.meters.fx_gain_db(fx)));
            }
        }
        for scope in [Scope::DenoiseIn, Scope::DenoiseOut, Scope::Eq] {
            self.spectrum(scope as usize, far, &mut out);
        }
        out
    }

    fn spectrum(&mut self, i: usize, far: Option<&Shared>, out: &mut Vec<f32>) {
        let recent = &mut self.recent[i];
        let mut fresh = self.scopes[i].slots();
        if let Ok(chunk) = self.scopes[i].read_chunk(fresh) {
            let skip = fresh.saturating_sub(N);
            recent.drain(..fresh.min(N));
            recent.extend(chunk.into_iter().skip(skip));
        }
        if let Some(m) = far {
            let end = m.written[i].load(Acquire);
            fresh = end.wrapping_sub(self.seen[i]) as usize;
            self.seen[i] = end;
            for (k, s) in recent.iter_mut().enumerate() {
                let at = end.wrapping_sub((N - k) as u32) as usize % SCOPE;
                let v = f32::from_bits(m.scopes[i][at].load(Relaxed));
                *s = if v.is_finite() { v } else { 0.0 };
            }
        }
        // No new sound for a while: the effect is off or nothing is playing.
        self.quiet[i] = if fresh > 0 { 0 } else { self.quiet[i].saturating_add(1) };
        if self.quiet[i] > 4 {
            out.extend([0.0; POINTS]);
            return;
        }
        for ((t, s), w) in self.time.iter_mut().zip(recent.iter()).zip(&self.window) {
            *t = s * w;
        }
        let _ = self.fft.process(&mut self.time, &mut self.spec);
        let hz = RATE / N as f32;
        let bin = |p: f32| 20.0 * 1000f32.powf(p) / hz;
        for p in 0..POINTS {
            let mid = p as f32 / (POINTS - 1) as f32;
            let half = 0.5 / (POINTS - 1) as f32;
            let (lo, hi) = (bin(mid - half), bin(mid + half));
            let last = self.spec.len() - 1;
            let mag = if hi - lo < 1.0 {
                // Low notes share bins, so blend the two nearest.
                let at = bin(mid);
                let k = (at as usize).min(last - 1);
                let (a, b) = (self.spec[k].norm(), self.spec[k + 1].norm());
                a + (b - a) * at.fract()
            } else {
                (lo.ceil() as usize..=(hi as usize).min(last)).map(|k| self.spec[k].norm()).fold(0.0, f32::max)
            };
            // Hann halves the level. Music falls about 3 dB per octave, so tilt it flat.
            let db = 20.0 * (mag * 4.0 / N as f32).max(1e-9).log10() + 3.0 * (20.0 * 1000f32.powf(mid) / 1000.0).log2();
            out.push(((db + 84.0) / 84.0).clamp(0.0, 1.0));
        }
    }
}
