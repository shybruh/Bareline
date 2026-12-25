//! Effects. Each one works in place on stereo 48 kHz blocks of any size, and
//! never allocates after it has been created.

pub mod denoise;
pub mod dynamics;
pub mod eq;
pub mod limiter;
pub mod pitch;
pub mod preamp;
pub mod reverb;
pub mod saturation;

use crate::settings::{Chain, EFFECTS, FX, PARAMS, VSTS};
use crate::vst;

pub type Frame = [f32; 2];
pub const RATE: f32 = 48_000.0;
/// Longest block any effect is handed.
pub const BLOCK: usize = 480;

pub fn db_to_gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// Floors at -120 dB.
pub fn gain_to_db(gain: f32) -> f32 {
    20.0 * gain.max(1e-6).log10()
}

pub fn peak(block: &[Frame]) -> f32 {
    block.iter().fold(0.0, |m, f| m.max(f[0].abs()).max(f[1].abs()))
}

/// One-pole smoothing factor that covers 63% of the way in `ms`.
pub(crate) fn pole(ms: f32) -> f32 {
    (-1.0 / (ms.max(0.01) * 0.001 * RATE)).exp()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Fx {
    Denoise,
    Gate,
    Eq,
    Comp,
    Deess,
    Level,
    Limiter,
    Saturation,
    Reverb,
    Pitch,
    Preamp,
    /// Any plugin.
    Vst,
}

pub trait Effect: Send {
    fn set(&mut self, params: &[f32; PARAMS]);
    fn process(&mut self, block: &mut [Frame]);
    /// Forget past audio. Called when the effect is switched on.
    fn reset(&mut self);
    /// How much the effect is changing the level right now, in dB.
    fn gain_db(&self) -> f32 {
        0.0
    }
}

/// What the UI draws for one effect.
#[derive(Clone, Copy, Default)]
pub struct Tap {
    pub input_db: f32,
    pub gain_db: f32,
}

const FADE: f32 = 1.0 / (0.01 * RATE);

/// All effects of one channel. They always exist, so adding, removing and
/// reordering them is only a change of settings.
pub struct Rack {
    fx: [Box<dyn Effect>; FX],
    eq: Box<eq::Eq>,
    /// 0 is bypassed, 1 is fully on. Moves slowly to avoid clicks.
    mix: [f32; EFFECTS],
    chain: Chain,
    pub taps: [Tap; FX],
}

impl Default for Rack {
    fn default() -> Self {
        Self {
            fx: [
                Box::<denoise::Denoise>::default(),
                Box::<dynamics::Gate>::default(),
                Box::new(Nothing),
                Box::<dynamics::Comp>::default(),
                Box::<dynamics::Deess>::default(),
                Box::<dynamics::Level>::default(),
                Box::<limiter::Limiter>::default(),
                Box::<saturation::Saturation>::default(),
                Box::<reverb::Reverb>::default(),
                Box::<pitch::Pitch>::default(),
                Box::<preamp::Preamp>::default(),
            ],
            eq: Box::default(),
            mix: [0.0; EFFECTS],
            chain: Chain::default(),
            taps: [Tap::default(); FX],
        }
    }
}

/// Holds the EQ's place in the list; it takes bands instead of knobs.
struct Nothing;
impl Effect for Nothing {
    fn set(&mut self, _: &[f32; PARAMS]) {}
    fn process(&mut self, _: &mut [Frame]) {}
    fn reset(&mut self) {}
}

impl Rack {
    pub fn set(&mut self, chain: &Chain) {
        let old = self.chain;
        for i in 0..VSTS {
            // A different plugin took this place.
            if chain.vst[i] != old.vst[i] {
                self.mix[FX + i] = 0.0;
            }
        }
        for i in 0..FX {
            let has = |c: &Chain| c.order[..c.len].contains(&(i as u8));
            if !has(chain) {
                self.mix[i] = 0.0;
            } else if !has(&old) {
                self.start(i);
            }
            if i != Fx::Eq as usize {
                self.fx[i].set(&chain.params[i]);
            }
        }
        self.eq.set(&chain.bands);
        self.chain = *chain;
    }

    fn start(&mut self, i: usize) {
        self.mix[i] = 0.0;
        self.taps[i] = Tap::default();
        if i == Fx::Eq as usize { self.eq.reset() } else { self.fx[i].reset() }
    }

    /// `watch` is called around each effect, for the graphs.
    pub fn process(&mut self, block: &mut [Frame], mut watch: impl FnMut(Fx, bool, &[Frame])) {
        for part in block.chunks_mut(BLOCK) {
            for k in 0..self.chain.len {
                let i = self.chain.order[k] as usize;
                let fx = FX_ORDER.get(i).copied().unwrap_or(Fx::Vst);
                if let Some(tap) = self.taps.get_mut(i) {
                    tap.input_db = gain_to_db(peak(part));
                }
                watch(fx, false, part);
                self.run(i, part);
                watch(fx, true, part);
            }
        }
    }

    fn run(&mut self, i: usize, part: &mut [Frame]) {
        let target = if self.chain.on[i] { 1.0 } else { 0.0 };
        if self.mix[i] == 0.0 {
            if target == 0.0 {
                if i < FX {
                    self.taps[i].gain_db = 0.0;
                }
                return;
            }
            if i < FX {
                self.start(i);
            }
        }
        let fading = self.mix[i] != target;
        let mut dry = [[0.0; 2]; BLOCK];
        if fading {
            dry[..part.len()].copy_from_slice(part);
        }
        if i >= FX {
            // Leaves the sound alone if the plugin isn't there.
            vst::process(self.chain.vst[i - FX], part);
        } else if i == Fx::Eq as usize {
            self.eq.process(part);
        } else {
            self.fx[i].process(part);
            self.taps[i].gain_db = self.fx[i].gain_db();
        }
        if fading {
            for (out, dry) in part.iter_mut().zip(&dry) {
                let m = &mut self.mix[i];
                *m = if target > *m { (*m + FADE).min(target) } else { (*m - FADE).max(target) };
                for c in 0..2 {
                    out[c] = dry[c] + (out[c] - dry[c]) * *m;
                }
            }
        }
    }
}

const FX_ORDER: [Fx; FX] = [
    Fx::Denoise,
    Fx::Gate,
    Fx::Eq,
    Fx::Comp,
    Fx::Deess,
    Fx::Level,
    Fx::Limiter,
    Fx::Saturation,
    Fx::Reverb,
    Fx::Pitch,
    Fx::Preamp,
];

#[cfg(test)]
mod tests;
