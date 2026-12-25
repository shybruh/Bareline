//! Queues in, effects, faders, queues out. No devices, so it can be tested.

use crate::dsp::{db_to_gain, limiter::Limiter, Effect, Frame, Fx, Rack, BLOCK};
use crate::resample::Rate;
use crate::settings::{Settings, CHANNELS, FX, PARAMS};
use crate::tap::Tap;
use rtrb::Producer;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};
use std::sync::Arc;

/// Live values for the UI. The audio thread writes, anyone can read.
#[derive(Default)]
pub struct Meters {
    /// Peak since last read for each channel after its fader, then main.
    peaks: [[AtomicU32; 2]; CHANNELS + 1],
    fx_in: [AtomicU32; FX],
    fx_gain: [AtomicU32; FX],
    /// The channel whose effects are on screen.
    pub watched: AtomicUsize,
    pub gaps: AtomicU32,
}

impl Meters {
    fn peak(&self, at: usize, block: &[Frame]) {
        for c in 0..2 {
            let top = block.iter().fold(0.0f32, |m, f| m.max(f[c].abs()));
            // Positive floats sort the same as their bits.
            self.peaks[at][c].fetch_max(top.to_bits(), Relaxed);
        }
    }
    pub fn take_peak(&self, at: usize, side: usize) -> f32 {
        f32::from_bits(self.peaks[at][side].swap(0, Relaxed))
    }
    pub fn take_fx_input(&self, fx: usize) -> f32 {
        f32::from_bits(self.fx_in[fx].swap(0, Relaxed))
    }
    pub fn fx_gain_db(&self, fx: usize) -> f32 {
        f32::from_bits(self.fx_gain[fx].load(Relaxed))
    }
}

/// Sound copied out for the graphs.
#[derive(Clone, Copy)]
pub enum Scope {
    DenoiseIn,
    DenoiseOut,
    Eq,
}
pub const SCOPES: usize = 3;

pub struct Feed {
    pub id: u64,
    pub channel: usize,
    pub rate: Rate,
}

pub struct Route {
    pub id: u64,
    pub channel: usize,
    pub tx: Producer<Frame>,
}

struct Strip {
    rack: Rack,
    gain: f32,
    to_main: f32,
    /// 0 while muted, for recordings.
    heard: f32,
    /// Frames since the last sound. Long tails need to finish first.
    silent: usize,
}

const TAIL: usize = 48_000 * 12;

pub struct Mixer {
    settings: Settings,
    strips: [Strip; CHANNELS],
    main_gain: f32,
    guard: Limiter,
    pub feeds: Vec<Feed>,
    pub routes: Vec<Route>,
    scopes: [Producer<f32>; SCOPES],
    meters: Arc<Meters>,
    tap: Tap,
    /// Frames since anything was sent to main.
    pub main_silent: usize,
}

impl Mixer {
    pub fn new(meters: Arc<Meters>, scopes: [Producer<f32>; SCOPES], tap: Tap) -> Self {
        let mut guard = Limiter::default();
        let mut p = [0.0; PARAMS];
        p[..2].copy_from_slice(&[-0.1, 60.0]);
        guard.set(&p);
        debug_assert!(db_to_gain(-0.1) < 1.0);
        Self {
            settings: Settings::default(),
            strips: std::array::from_fn(|_| Strip { rack: Rack::default(), gain: 0.0, to_main: 0.0, heard: 0.0, silent: TAIL }),
            main_gain: 0.0,
            guard,
            feeds: Vec::with_capacity(64),
            routes: Vec::with_capacity(16),
            scopes,
            meters,
            tap,
            main_silent: TAIL,
        }
    }

    pub fn set(&mut self, s: Settings) {
        for (strip, new) in self.strips.iter_mut().zip(&s.strips) {
            strip.rack.set(&new.chain);
        }
        self.settings = s;
    }

    /// Nothing comes in, nobody records and the last sound has long faded.
    pub fn asleep(&self) -> bool {
        self.feeds.is_empty() && !self.tap.on() && self.strips.iter().all(|s| s.silent >= TAIL)
    }

    /// Fills `out` with the main mix.
    pub fn process(&mut self, out: &mut [Frame]) {
        for part in out.chunks_mut(BLOCK) {
            part.fill([0.0; 2]);
            self.block(part);
        }
    }

    fn block(&mut self, main: &mut [Frame]) {
        let n = main.len();
        let watched = self.meters.watched.load(Relaxed);
        let recording = self.tap.on();
        let mut take = [[[0.0; 2]; CHANNELS]; BLOCK];
        // What Windows plays without us. Only for the meter.
        let mut direct = [[0.0f32; 2]; BLOCK];
        for i in 0..CHANNELS {
            let mut buf = [[0.0; 2]; BLOCK];
            let buf = &mut buf[..n];
            for feed in self.feeds.iter_mut().filter(|f| f.channel == i) {
                let before = feed.rate.gaps;
                feed.rate.add_to(buf);
                self.meters.gaps.fetch_add(feed.rate.gaps - before, Relaxed);
            }
            let strip = &mut self.strips[i];
            let set = &self.settings.strips[i];
            let sound = buf.iter().any(|f| f[0].abs().max(f[1].abs()) > 1e-6);
            strip.silent = if sound { 0 } else { (strip.silent + n).min(TAIL) };
            if strip.silent < TAIL {
                let scopes = &mut self.scopes;
                strip.rack.process(buf, |fx, after, audio| {
                    if i != watched {
                        return;
                    }
                    let scope = match (fx, after) {
                        (Fx::Denoise, false) => Scope::DenoiseIn,
                        (Fx::Denoise, true) => Scope::DenoiseOut,
                        (Fx::Eq, true) => Scope::Eq,
                        _ => return,
                    };
                    let tx = &mut scopes[scope as usize];
                    for f in audio {
                        let _ = tx.push((f[0] + f[1]) / 2.0);
                    }
                });
                if i == watched {
                    for (k, tap) in strip.rack.taps.iter().enumerate() {
                        self.meters.fx_in[k].fetch_max(db_to_gain(tap.input_db).to_bits(), Relaxed);
                        self.meters.fx_gain[k].store(tap.gain_db.to_bits(), Relaxed);
                    }
                }
                if recording {
                    let to = if set.gain > 0.0 { 1.0 } else { 0.0 };
                    for (t, f) in take.iter_mut().zip(buf.iter()) {
                        strip.heard += (to - strip.heard) * 0.004;
                        t[i] = f.map(|s| if s.is_finite() { s * strip.heard } else { 0.0 });
                    }
                }
                let to = if set.to_main && !set.direct { 1.0 } else { 0.0 };
                for ((f, m), d) in buf.iter_mut().zip(main.iter_mut()).zip(&mut direct) {
                    // About 5 ms, enough that faders and mutes don't click.
                    strip.gain += (set.gain - strip.gain) * 0.004;
                    strip.to_main += (to - strip.to_main) * 0.004;
                    for c in 0..2 {
                        f[c] *= strip.gain;
                        if !f[c].is_finite() {
                            f[c] = 0.0;
                        }
                        m[c] += f[c] * strip.to_main;
                        if set.direct {
                            d[c] += f[c];
                        }
                    }
                }
                self.meters.peak(i, buf);
            } else {
                strip.gain = set.gain;
                strip.to_main = if set.to_main && !set.direct { 1.0 } else { 0.0 };
            }
            for route in self.routes.iter_mut().filter(|r| r.channel == i) {
                for f in buf.iter() {
                    let _ = route.tx.push(f.map(|s| s.clamp(-1.0, 1.0)));
                }
            }
        }
        if recording {
            self.tap.put(&take[..n]);
        }
        let sound = main.iter().any(|f| f[0].abs().max(f[1].abs()) > 1e-6);
        self.main_silent = if sound { 0 } else { (self.main_silent + n).min(TAIL) };
        if self.main_silent >= TAIL {
            self.main_gain = self.settings.main_gain;
        } else {
            for f in main.iter_mut() {
                self.main_gain += (self.settings.main_gain - self.main_gain) * 0.004;
                f[0] *= self.main_gain;
                f[1] *= self.main_gain;
            }
            // Several loud channels at once can add up past full scale.
            self.guard.process(main);
        }
        for (d, m) in direct.iter_mut().zip(main.iter()) {
            for c in 0..2 {
                d[c] = d[c] * self.main_gain + m[c];
            }
        }
        self.meters.peak(CHANNELS, &direct[..n]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::peak;
    use rtrb::RingBuffer;

    fn mixer() -> (Mixer, Arc<Meters>) {
        let meters = Arc::new(Meters::default());
        let scopes = std::array::from_fn(|_| RingBuffer::new(4096).0);
        (Mixer::new(meters.clone(), scopes, crate::tap::tap().0), meters)
    }

    fn feed(m: &mut Mixer, channel: usize, value: f32) {
        let (mut tx, rx) = RingBuffer::new(48_000);
        while tx.push([value; 2]).is_ok() {}
        m.feeds.push(Feed { id: channel as u64, channel, rate: Rate::new(rx, 46_000) });
    }

    fn settle(m: &mut Mixer) -> Vec<Frame> {
        let mut out = vec![[0.0; 2]; 24_000];
        m.process(&mut out);
        out.split_off(20_000)
    }

    #[test]
    fn mixes_routes_and_mutes() {
        let (mut m, meters) = mixer();
        feed(&mut m, 0, 0.25);
        feed(&mut m, 3, 0.5);
        let (tx, mut mic_out) = RingBuffer::new(48_000);
        m.routes.push(Route { id: 9, channel: 3, tx });
        let mut s = Settings { main_gain: 1.0, ..Default::default() };
        s.strips[0].gain = 0.5;
        s.strips[0].to_main = true;
        s.strips[3].gain = 1.0;
        m.set(s);
        let out = settle(&mut m);
        assert!((out[0][0] - 0.125).abs() < 1e-3, "{:?}", out[0]);
        // The mic goes to its own output and not to your ears.
        let sent: Vec<Frame> = std::iter::from_fn(|| mic_out.pop().ok()).collect();
        assert_eq!(sent.len(), 24_000);
        assert!((sent[20_000][0] - 0.5).abs() < 1e-3);
        assert!((meters.take_peak(0, 0) - 0.125).abs() < 2e-3);
        assert_eq!(meters.take_peak(0, 0), 0.0);
        s.strips[0].gain = 0.0;
        m.set(s);
        let out = settle(&mut m);
        assert!(peak(&out) < 1e-3);
    }

    #[test]
    fn only_listens_in_on_direct_channels() {
        let (mut m, meters) = mixer();
        feed(&mut m, 0, 0.5);
        let mut s = Settings { main_gain: 0.5, ..Default::default() };
        s.strips[0].gain = 0.5;
        s.strips[0].to_main = true;
        s.strips[0].direct = true;
        m.set(s);
        settle(&mut m);
        meters.take_peak(0, 0);
        meters.take_peak(CHANNELS, 0);
        let out = settle(&mut m);
        assert_eq!(peak(&out), 0.0);
        assert!((meters.take_peak(0, 0) - 0.25).abs() < 1e-3);
        assert!((meters.take_peak(CHANNELS, 0) - 0.125).abs() < 1e-3);
    }

    #[test]
    fn main_never_clips() {
        let (mut m, _) = mixer();
        for c in 0..3 {
            feed(&mut m, c, 0.9);
        }
        let mut s = Settings { main_gain: 1.0, ..Default::default() };
        for c in 0..3 {
            s.strips[c].gain = 1.0;
            s.strips[c].to_main = true;
        }
        m.set(s);
        let out = settle(&mut m);
        assert!(peak(&out) <= 1.0 && peak(&out) > 0.9);
    }
}
