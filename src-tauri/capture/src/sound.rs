//! Turns what the mixer hands out into one AAC track per channel, plus one of
//! everything together for players that only play the first.

use crate::aac::{Aac, BITRATE, FRAME};
use crate::Time;
use bareline_audio::dsp::limiter::Limiter;
use bareline_audio::dsp::Effect;
use bareline_audio::settings::{CHANNELS, PARAMS};
use bareline_audio::tap::Moment;
use std::collections::VecDeque;
use std::sync::Arc;
use windows_core::Result;

pub const TRACKS: usize = CHANNELS + 1;
pub const NAMES: [&str; TRACKS] = ["All", "Game", "Chat", "Media", "Mic"];

const SAMPLE: f64 = 10_000_000.0 / 48_000.0;
/// Off by more than this means sound went missing, not just that Windows was
/// a little early or late.
const GAP: f64 = 1_000_000.0;
/// After this long it is a new start rather than a gap.
const RESET: f64 = 20_000_000.0;

#[derive(Clone)]
pub struct Packet {
    /// When its first sample is heard.
    pub at: Time,
    pub data: Arc<[u8]>,
}

/// Lines sound up with the clock.
#[derive(Default)]
struct Line {
    next: Option<f64>,
}

#[derive(Debug, PartialEq)]
enum Fit {
    /// Goes after this many samples of silence.
    After(usize),
    /// Too early, leave it out.
    Skip,
    Restart,
}

impl Line {
    fn fit(&mut self, at: Time) -> Fit {
        let at = at as f64;
        let Some(next) = self.next else {
            self.next = Some(at + SAMPLE);
            return Fit::After(0);
        };
        let off = at - next;
        if off.abs() > RESET {
            self.next = Some(at + SAMPLE);
            return Fit::Restart;
        }
        if off < -GAP {
            return Fit::Skip;
        }
        if off > GAP {
            self.next = Some(at + SAMPLE);
            return Fit::After((off / SAMPLE) as usize);
        }
        // Sound cards run slightly fast or slow, so follow the clock slowly.
        self.next = Some(next + SAMPLE + off * 1e-5);
        Fit::After(0)
    }
}

pub struct Tracks {
    rate: u32,
    line: Line,
    encoders: Vec<Aac>,
    /// Start times of packets still inside the encoders.
    starts: [VecDeque<Time>; TRACKS],
    pcm: Box<[[[i16; 2]; FRAME]; TRACKS]>,
    filled: usize,
    guard: Limiter,
}

impl Tracks {
    pub fn new() -> Result<Self> {
        Self::some(TRACKS, BITRATE)
    }

    /// Only the first few, where 1 is just everything together.
    pub fn some(count: usize, rate: u32) -> Result<Self> {
        let mut guard = Limiter::default();
        let mut p = [0.0; PARAMS];
        p[..2].copy_from_slice(&[-0.5, 60.0]);
        guard.set(&p);
        Ok(Self {
            rate,
            line: Line::default(),
            encoders: (0..count).map(|_| Aac::new(rate)).collect::<Result<_>>()?,
            starts: Default::default(),
            pcm: Box::new([[[0; 2]; FRAME]; TRACKS]),
            filled: 0,
            guard,
        })
    }

    /// `sink` gets the track and the packet. True if everything before this
    /// should be forgotten.
    pub fn put(&mut self, m: Moment, sink: &mut impl FnMut(usize, Packet)) -> Result<bool> {
        let mut restart = false;
        match self.line.fit(m.at) {
            Fit::Skip => return Ok(false),
            Fit::Restart => {
                let line = std::mem::take(&mut self.line);
                *self = Self::some(self.encoders.len(), self.rate)?;
                self.line = line;
                restart = true;
            }
            Fit::After(n) => {
                for i in 0..n {
                    let at = m.at - ((n - i) as f64 * SAMPLE) as i64;
                    self.sample(at, &[[0.0; 2]; CHANNELS], sink)?;
                }
            }
        }
        let at = self.line.next.map_or(m.at, |n| (n - SAMPLE) as i64);
        self.sample(at, &m.sound, sink)?;
        Ok(restart)
    }

    fn sample(&mut self, at: Time, sound: &[[f32; 2]; CHANNELS], sink: &mut impl FnMut(usize, Packet)) -> Result<()> {
        if self.filled == 0 {
            self.starts.iter_mut().for_each(|s| s.push_back(at));
        }
        let to_i16 = |v: f32| (v.clamp(-1.0, 1.0) * 32_767.0).round() as i16;
        let mut all = [[0.0f32; 2]];
        for (i, s) in sound.iter().enumerate() {
            self.pcm[i + 1][self.filled] = s.map(to_i16);
            all[0][0] += s[0];
            all[0][1] += s[1];
        }
        self.guard.process(&mut all);
        self.pcm[0][self.filled] = all[0].map(to_i16);
        self.filled += 1;
        if self.filled == FRAME {
            self.filled = 0;
            for (i, e) in self.encoders.iter_mut().enumerate() {
                let starts = &mut self.starts[i];
                e.put(&self.pcm[i], |data| {
                    if let Some(at) = starts.pop_front() {
                        sink(i, Packet { at, data: data.into() });
                    }
                })?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_clock_through_jitter_and_gaps() {
        let mut l = Line::default();
        // Blocks of 480 that arrive up to 10 ms off, from a card that is slow.
        let mut last = 0;
        for block in 0..6000i64 {
            let jitter = (block * 7919 % 200_000) - 100_000;
            for i in 0..480 {
                last = ((block * 480 + i) as f64 * SAMPLE * 1.0001) as i64;
                assert_eq!(l.fit(1_000_000_000 + last + jitter), Fit::After(0));
            }
        }
        let off = l.next.unwrap() - 1_000_000_000.0 - last as f64;
        assert!(off.abs() < 100_000.0, "{off}");
        // Half a second went missing.
        let Fit::After(n) = l.fit(l.next.unwrap() as i64 + 5_000_000) else { panic!() };
        assert!((n as i64 - 24_000).abs() < 10, "{n}");
        assert_eq!(l.fit(l.next.unwrap() as i64 - 2_000_000), Fit::Skip);
        assert_eq!(l.fit(l.next.unwrap() as i64 + 100_000_000), Fit::Restart);
    }
}
