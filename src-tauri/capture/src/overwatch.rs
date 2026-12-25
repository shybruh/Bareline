//! Finds the user's own kills in pictures of Overwatch.
//!
//! The game shows a tag with a skull below the crosshair for every
//! elimination: the enemy's name, then how much of the damage was the user's.
//! The kill cam shows the killer's tags, but those have no number. No text is
//! read, so names, languages and team colors don't matter.

use crate::{Time, SECOND};

/// The part with the tags, in a picture of 1920x1080.
const PART: (u32, u32, u32, u32) = (640, 740, W as u32, H as u32);
const W: usize = 640;
const H: usize = 160;

const SKULL: &[u8; SW * SH] = include_bytes!("../assets/overwatch-skull.gray");
const SW: usize = 30;
const SH: usize = 28;
/// A spot in the middle of the skull's forehead.
const FOREHEAD: (usize, usize) = (15, 9);

/// "ELIMINATED", as in "ELIMINATED SOMEONE'S TURRET", which is no kill.
const WORD: &[u8; WW * WH] = include_bytes!("../assets/overwatch-eliminated.gray");
const WW: usize = 84;
const WH: usize = 20;
/// Where the text begins, from the corner of the skull.
const TEXT: (usize, usize) = (34, 4);
/// How much of a name is compared.
const NAME: usize = 56;
/// From the edge of a tag to the skull.
const EDGE: usize = 8;

/// A tag is shown for less than this once it was last seen.
const GONE: Time = 3 * SECOND;

/// Which part of the screen to look at: left, top, width and height.
pub fn part((w, h): (u32, u32)) -> (u32, u32, u32, u32) {
    let scale = (w as f64 / 1920.0).min(h as f64 / 1080.0);
    let at = |v: u32| (v as f64 * scale).round() as u32;
    let (pw, ph) = (at(PART.2).min(w), at(PART.3).min(h));
    ((w - pw) / 2, h.saturating_sub(at(1080 - PART.1)).min(h - ph), pw, ph)
}

/// The darkest and the brightest color of every spot. White is high in both,
/// and a colored tag only in the second.
pub struct Look {
    low: Vec<u8>,
    high: Vec<u8>,
}

impl Look {
    /// `bgra` has `size` pixels, and gets the size it would have at 1080p.
    pub fn new(bgra: &[u8], size: (u32, u32)) -> Self {
        let (w, h) = (size.0 as usize, size.1 as usize);
        let spot = |i: usize, to: usize, from: usize| {
            let v = ((i as f32 + 0.5) * from as f32 / to as f32 - 0.5).clamp(0.0, (from - 1) as f32);
            (v as usize, (v as usize + 1).min(from - 1), v.fract())
        };
        let across: Vec<_> = (0..W).map(|x| spot(x, W, w)).collect();
        let (mut low, mut high) = (Vec::with_capacity(W * H), Vec::with_capacity(W * H));
        for y in 0..H {
            let (y0, y1, fy) = spot(y, H, h);
            for &(x0, x1, fx) in &across {
                let c = |i: usize| {
                    let p = |x: usize, y: usize| bgra[(y * w + x) * 4 + i] as f32;
                    let top = p(x0, y0) + (p(x1, y0) - p(x0, y0)) * fx;
                    let bottom = p(x0, y1) + (p(x1, y1) - p(x0, y1)) * fx;
                    (top + (bottom - top) * fy).round() as u8
                };
                let (b, g, r) = (c(0), c(1), c(2));
                low.push(b.min(g).min(r));
                high.push(b.max(g).max(r));
            }
        }
        Self { low, high }
    }

    /// How much the picture at this place looks like another one, up to 1.
    fn like(&self, (x, y): (usize, usize), other: &[u8], width: usize) -> f32 {
        let height = other.len() / width;
        if x + width > W || y + height > H {
            return 0.0;
        }
        let (mut a, mut b, mut aa, mut bb, mut ab) = (0u32, 0u32, 0u32, 0u32, 0u32);
        for (row, line) in other.chunks_exact(width).enumerate() {
            let from = (y + row) * W + x;
            for (p, q) in self.low[from..from + width].iter().zip(line) {
                let (p, q) = (*p as u32, *q as u32);
                a += p;
                b += q;
                aa += p * p;
                bb += q * q;
                ab += p * q;
            }
        }
        let n = other.len() as f32;
        let (a, b) = (a as f32 / n, b as f32 / n);
        let spread = (aa as f32 / n - a * a) * (bb as f32 / n - b * b);
        if spread < 1.0 {
            return 0.0;
        }
        (ab as f32 / n - a * b) / spread.sqrt()
    }

    /// The usual brightness of a piece of a tag.
    fn bright(&self, x: usize, y: usize, width: usize) -> u32 {
        let mut all: Vec<u8> = (y + 3..y + 23).flat_map(|y| &self.high[y * W + x..][..width]).copied().collect();
        all.sort_unstable();
        all[all.len() / 2] as u32
    }

    /// Corners of the skulls in tags that are the user's own kills.
    fn tags(&self) -> Vec<(usize, usize)> {
        let mut skulls: Vec<(f32, usize, usize)> = Vec::new();
        // Tags are in the middle, so they begin left of it.
        for y in 0..H - SH {
            for x in EDGE..W / 2 - SW {
                if self.low[(y + FOREHEAD.1) * W + x + FOREHEAD.0] < 150 {
                    continue;
                }
                let like = self.like((x, y), SKULL, SW);
                if like < 0.88 {
                    continue;
                }
                match skulls.iter_mut().find(|s| s.1.abs_diff(x) < SW && s.2.abs_diff(y) < SH) {
                    Some(s) if s.0 < like => *s = (like, x, y),
                    Some(_) => {}
                    None => skulls.push((like, x, y)),
                }
            }
        }
        skulls.iter().filter(|s| self.is_kill(s.1, s.2)).map(|s| (s.1, s.2)).collect()
    }

    fn is_kill(&self, x: usize, y: usize) -> bool {
        let left = x - EDGE;
        let right = W - left;
        // The number is on a darker background.
        let number = self.bright(right - 9, y, 4) * 100 < self.bright(left + 3, y, 3) * 93;
        let word = (0..9).any(|i| self.like((x + TEXT.0 + i % 3 - 1, y + TEXT.1 + i / 3 - 1), WORD, WW) > 0.75);
        number && !word
    }

    fn name(&self, (x, y): (usize, usize)) -> Vec<u8> {
        (0..WH).flat_map(|row| &self.low[(y + TEXT.1 + row) * W + x + TEXT.0..][..NAME]).copied().collect()
    }
}

struct Tag {
    name: Vec<u8>,
    first: Time,
    last: Time,
    counted: bool,
}

/// Remembers which tags were counted.
#[derive(Default)]
pub struct Counter {
    tags: Vec<Tag>,
}

impl Counter {
    /// When new kills happened. A tag counts once it was seen twice, because
    /// they are hard to tell apart while they slide in. Later ones push it
    /// down.
    pub fn feed(&mut self, look: &Look, at: Time) -> Vec<Time> {
        self.tags.retain(|t| at - t.last < GONE);
        let mut new = Vec::new();
        for (x, y) in look.tags() {
            let same = |name: &[u8]| (0..9).any(|i| look.like((x + TEXT.0 + i % 3 - 1, y + TEXT.1 + i / 3 - 1), name, NAME) > 0.7);
            match self.tags.iter_mut().find(|t| same(&t.name)) {
                Some(t) => {
                    t.last = at;
                    if !std::mem::replace(&mut t.counted, true) {
                        new.push(t.first);
                    }
                }
                None => self.tags.push(Tag { name: look.name((x, y)), first: at, last: at, counted: false }),
            }
        }
        new
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Screen(Vec<u8>);

    impl Screen {
        fn new() -> Self {
            // Something uneven behind the tags.
            Self((0..W * H).flat_map(|i| [(i % 97) as u8, (i % 61) as u8 + 40, (i / W % 50) as u8, 255]).collect())
        }

        fn fill(&mut self, x: usize, y: usize, w: usize, h: usize, color: [u8; 3]) {
            for y in y..y + h {
                for x in x..x + w {
                    self.0[(y * W + x) * 4..][..3].copy_from_slice(&color);
                }
            }
        }

        fn draw(&mut self, x: usize, y: usize, white: &[u8], width: usize) {
            for (i, v) in white.iter().enumerate() {
                let p = &mut self.0[((y + i / width) * W + x + i % width) * 4..][..3];
                p.iter_mut().for_each(|c| *c = (*c).max(*v));
            }
        }

        /// `name` makes different letters.
        fn tag(mut self, y: usize, half: usize, name: usize, number: bool, color: [u8; 3]) -> Self {
            let left = W / 2 - half;
            self.fill(left, y, half * 2, SH, color);
            if number {
                self.fill(W / 2 + half - 42, y + 3, 40, SH - 6, color.map(|c| (c as u32 * 77 / 100) as u8));
            }
            self.draw(left + EDGE, y, SKULL, SW);
            for i in 0..5 {
                let (w, h) = (2 + (name * 3 + i) % 5, 6 + (name * 5 + i * 3) % 9);
                self.fill(left + EDGE + TEXT.0 + 2 + i * 9, y + 7, w, h, [235; 3]);
            }
            self
        }

        fn look(&self) -> Look {
            Look::new(&self.0, (W as u32, H as u32))
        }
    }

    const PINK: [u8; 3] = [195, 5, 200];
    const RED: [u8; 3] = [40, 20, 200];

    #[test]
    fn counts_every_tag_once() {
        let mut c = Counter::default();
        let t = |tenths: i64| tenths * SECOND / 10;
        let mut feed = |s: &Screen, at| c.feed(&s.look(), t(at));
        let (nothing, one) = (Screen::new(), Screen::new().tag(21, 80, 1, true, PINK));
        assert_eq!((feed(&nothing, 0), feed(&one, 3), feed(&one, 6)), (vec![], vec![], vec![t(3)]));
        // Pushed down by the next one.
        let two = Screen::new().tag(21, 95, 2, true, PINK).tag(54, 80, 1, true, PINK);
        assert_eq!((feed(&two, 9), feed(&two, 12), feed(&two, 15)), (vec![], vec![t(9)], vec![]));
        // Behind the scoreboard for a moment.
        assert_eq!((feed(&nothing, 18), feed(&two, 30)), (vec![], vec![]));
        // The same enemy again, later, with other team colors.
        let red = Screen::new().tag(21, 80, 1, true, RED);
        assert_eq!((feed(&red, 120), feed(&red, 123)), (vec![], vec![t(120)]));
        // Too short to be sure.
        let short = Screen::new().tag(21, 70, 4, true, PINK);
        assert_eq!((feed(&short, 200), feed(&nothing, 203), feed(&nothing, 240)), (vec![], vec![], vec![]));
    }

    #[test]
    fn leaves_out_the_kill_cam_and_turrets() {
        assert!(Screen::new().tag(21, 47, 3, false, PINK).look().tags().is_empty());
        let mut turret = Screen::new().tag(21, 170, 9, true, PINK);
        turret.fill(W / 2 - 170 + EDGE + TEXT.0, 21, WW, SH, PINK);
        turret.draw(W / 2 - 170 + EDGE + TEXT.0, 21 + TEXT.1, WORD, WW);
        assert!(turret.look().tags().is_empty());
    }

    #[test]
    fn fits_every_screen() {
        assert_eq!(part((1920, 1080)), PART);
        assert_eq!(part((2560, 1440)), (853, 987, 853, 213));
        assert_eq!(part((3440, 1440)), (1293, 987, 853, 213));
        for size in [(1, 1), (640, 480), (1280, 720), (1920, 1200), (3840, 2160), (400, 3000)] {
            let (x, y, w, h) = part(size);
            assert!(x + w <= size.0 && y + h <= size.1, "{size:?}");
        }
    }
}
