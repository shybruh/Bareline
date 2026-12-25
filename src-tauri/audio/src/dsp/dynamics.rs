//! Effects that react to loudness. Both sides always move together, so the
//! stereo image stays put.

use super::eq::{Band, BandKind, Biquad};
use super::{db_to_gain, gain_to_db, pole, Effect, Frame, RATE};
use crate::settings::PARAMS;

fn loudest(f: &Frame) -> f32 {
    f[0].abs().max(f[1].abs())
}

/// Follows the top of the waveform: instant up, short fall.
#[derive(Default)]
struct Envelope(f32);

impl Envelope {
    #[inline]
    fn run(&mut self, x: f32, fall: f32) -> f32 {
        self.0 = if x > self.0 { x } else { x + (self.0 - x) * fall };
        self.0
    }
}

fn scale(f: &mut Frame, gain: f32) {
    f[0] *= gain;
    f[1] *= gain;
}

#[derive(Default)]
pub struct Gate {
    open_at: f32,
    close_at: f32,
    floor: f32,
    attack: f32,
    release: f32,
    fall: f32,
    hold: u32,
    held: u32,
    open: bool,
    env: Envelope,
    gain: f32,
}

impl Effect for Gate {
    fn set(&mut self, p: &[f32; PARAMS]) {
        let [threshold, range, attack, hold, release, ..] = *p;
        self.open_at = db_to_gain(threshold);
        // Closes a little lower than it opens, so it doesn't chatter.
        self.close_at = db_to_gain(threshold - 4.0);
        self.floor = db_to_gain(-range);
        self.attack = pole(attack / 3.0);
        self.release = pole(release / 3.0);
        self.fall = pole(10.0);
        self.hold = (hold * 0.001 * RATE) as u32;
    }

    fn process(&mut self, block: &mut [Frame]) {
        for f in block {
            let level = self.env.run(loudest(f), self.fall);
            if level >= self.open_at {
                self.open = true;
                self.held = self.hold;
            } else if level < self.close_at {
                if self.held > 0 { self.held -= 1 } else { self.open = false }
            }
            let (to, k) = if self.open { (1.0, self.attack) } else { (self.floor, self.release) };
            self.gain = to + (self.gain - to) * k;
            scale(f, self.gain);
        }
    }

    fn reset(&mut self) {
        self.env.0 = 0.0;
        self.open = false;
        self.held = 0;
        self.gain = self.floor;
    }

    fn gain_db(&self) -> f32 {
        gain_to_db(self.gain)
    }
}

#[derive(Default)]
pub struct Comp {
    threshold: f32,
    slope: f32,
    knee: f32,
    attack: f32,
    release: f32,
    fall: f32,
    makeup: f32,
    makeup_now: f32,
    /// How quickly `lows` follows the sound, or 0 to listen to everything.
    lows_k: f32,
    lows: Frame,
    env: Envelope,
    /// Current reduction in dB, zero or below.
    cut: f32,
}

impl Comp {
    fn curve(&self, db: f32) -> f32 {
        let over = db - self.threshold;
        if self.knee > 0.0 && over.abs() <= self.knee / 2.0 {
            self.slope * (over + self.knee / 2.0).powi(2) / (2.0 * self.knee)
        } else if over > 0.0 {
            self.slope * over
        } else {
            0.0
        }
    }
}

impl Effect for Comp {
    fn set(&mut self, p: &[f32; PARAMS]) {
        let [threshold, ratio, knee, attack, release, makeup, lows] = *p;
        self.threshold = threshold;
        self.slope = 1.0 / ratio.max(1.0) - 1.0;
        self.knee = knee;
        self.attack = pole(attack);
        self.release = pole(release);
        self.fall = pole(20.0);
        self.makeup = makeup;
        // The bottom of the knob means off.
        self.lows_k = if lows > 20.0 { 1.0 - (-std::f32::consts::TAU * lows.min(1000.0) / RATE).exp() } else { 0.0 };
        if self.lows_k == 0.0 {
            self.lows = [0.0; 2];
        }
    }

    fn process(&mut self, block: &mut [Frame]) {
        for f in block {
            // Bass still gets turned down with the rest, it just doesn't
            // cause it.
            let mut heard = *f;
            for (h, low) in heard.iter_mut().zip(&mut self.lows) {
                *low += (*h - *low) * self.lows_k;
                *h -= *low;
            }
            let level = self.env.run(loudest(&heard), self.fall);
            let want = self.curve(gain_to_db(level));
            let k = if want < self.cut { self.attack } else { self.release };
            self.cut = want + (self.cut - want) * k;
            self.makeup_now += (self.makeup - self.makeup_now) * 0.002;
            scale(f, db_to_gain(self.cut + self.makeup_now));
        }
    }

    fn reset(&mut self) {
        self.env.0 = 0.0;
        self.lows = [0.0; 2];
        self.cut = 0.0;
        self.makeup_now = self.makeup;
    }

    fn gain_db(&self) -> f32 {
        self.cut
    }
}

/// Dips one band while it is louder than the threshold.
#[derive(Default)]
pub struct Deess {
    freq: f32,
    threshold: f32,
    range: f32,
    fall: f32,
    listen: Biquad,
    dip: Biquad,
    env: Envelope,
    cut: f32,
}

const DEESS_STEP: usize = 16;

impl Effect for Deess {
    fn set(&mut self, p: &[f32; PARAMS]) {
        let [freq, threshold, range, ..] = *p;
        self.freq = freq.clamp(1000.0, 16_000.0);
        self.threshold = threshold;
        self.range = range;
        self.fall = pole(15.0);
        self.listen.set_bandpass(self.freq, 1.4);
    }

    fn process(&mut self, block: &mut [Frame]) {
        for part in block.chunks_mut(DEESS_STEP) {
            let mut level = 0.0;
            for f in part.iter() {
                level = self.env.run(loudest(&self.listen.run(*f)), self.fall);
            }
            let want = -(gain_to_db(level) - self.threshold).clamp(0.0, self.range);
            // About 1 ms down, 30 ms back up.
            let k = if want < self.cut { 0.3 } else { 0.011 };
            self.cut += (want - self.cut) * k;
            self.dip.set(&Band { kind: BandKind::Peak, freq: self.freq, gain: self.cut, q: 2.0, on: true });
            for f in part {
                *f = self.dip.run(*f);
            }
        }
    }

    fn reset(&mut self) {
        self.listen.reset();
        self.dip.reset();
        self.env.0 = 0.0;
        self.cut = 0.0;
    }

    fn gain_db(&self) -> f32 {
        self.cut
    }
}

/// Slowly brings quiet and loud speech to the same loudness.
#[derive(Default)]
pub struct Level {
    target: f32,
    boost: f32,
    speed: f32,
    window: f32,
    power: f32,
    gain: f32,
}

/// Below this it is a pause, not quiet speech, so the gain stays where it is.
const PAUSE_DB: f32 = -50.0;

impl Effect for Level {
    fn set(&mut self, p: &[f32; PARAMS]) {
        let [target, boost, speed, ..] = *p;
        self.target = target;
        self.boost = boost;
        self.speed = pole(speed);
        self.window = pole(60.0);
    }

    fn process(&mut self, block: &mut [Frame]) {
        for f in block {
            // Peak of a sine with the same power, so the target reads like the meters.
            let x = f[0] * f[0] + f[1] * f[1];
            self.power = x + (self.power - x) * self.window;
            let level = gain_to_db(self.power.sqrt());
            if level > PAUSE_DB {
                let want = (self.target - level).clamp(-24.0, self.boost);
                self.gain = want + (self.gain - want) * self.speed;
            }
            scale(f, db_to_gain(self.gain));
        }
    }

    fn reset(&mut self) {
        self.power = 0.0;
        self.gain = 0.0;
    }

    fn gain_db(&self) -> f32 {
        self.gain
    }
}
