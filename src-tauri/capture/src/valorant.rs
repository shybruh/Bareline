//! Finds the user's own kills in pictures of Valorant.
//!
//! The kill feed shows the user in yellow: at the left end of a row for a
//! kill, and at the right end for a death. No text is read, so names,
//! languages, agents and weapons don't matter.

use crate::{Time, SECOND};

/// The part with the kill feed, in a picture of 1920x1080. It stays in the
/// top right corner.
const PART: (u32, u32, u32, u32) = (1160, 90, 740, 330);
/// Height of a row.
const ROW: f32 = 34.0;
/// Width of the line around the user's end of a row. Some portraits leave
/// nothing else of the yellow behind them.
const LINE: f32 = 2.0;
/// Rows are always wider than this, so what is further right is a death.
const LEAST: f32 = 200.0;

/// A row is shown for less than this once it was last seen.
const GONE: Time = 3 * SECOND;

/// Which part of the screen to look at: left, top, width and height.
pub fn part((w, h): (u32, u32)) -> (u32, u32, u32, u32) {
    // Goes by the height alone, also in 4:3 and when that is stretched.
    let scale = h as f64 / 1080.0;
    let at = |v: u32| (v as f64 * scale).round() as u32;
    let (pw, ph) = (at(PART.2).min(w), at(PART.3).min(h));
    let right = at(1920 - PART.0 - PART.2);
    ((w - pw).saturating_sub(right), at(PART.1).min(h - ph), pw, ph)
}

/// Where the user's kills begin, as they would be at 1080p, from the top.
pub fn rows(bgra: &[u8], (w, h): (u32, u32)) -> Vec<(f32, f32)> {
    let (w, h) = (w as usize, h as usize);
    let scale = h as f32 / PART.3 as f32;
    let px = |v: f32| (v * scale).round() as usize;
    let color = |x: usize, y: usize| {
        let p = &bgra[(y * w + x) * 4..][..3];
        (p[2] as i32, p[1] as i32, p[0] as i32)
    };
    let yellow = |x: usize, y: usize, off: i32| {
        let (r, g, b) = color(x, y);
        (r - 231).abs() < off && (g - 235).abs() < off && (b - 119).abs() < off * 3 / 2
    };
    // The frame turns green further right.
    let frame = |x: usize, y: usize| {
        let (r, g, b) = color(x, y);
        g > 150 && g - b > 35 && r - b > 20 && (r - g).abs() < 45
    };
    let (least, most) = (px(ROW * 0.82), px(ROW * 1.12));
    let (thick, long) = (px(LINE).max(1), px(60.0));
    let mut found: Vec<(usize, usize)> = Vec::new();
    for x in 0..w.saturating_sub(px(LEAST)) {
        let mut y = 0;
        while y < h {
            if !yellow(x, y, 16) {
                y += 1;
                continue;
            }
            let top = y;
            while y < h && yellow(x, y, 16) {
                y += 1;
            }
            let tall = y - top;
            if tall < least || tall > most || found.iter().any(|f| f.1.abs_diff(top) < least) {
                continue;
            }
            // Edges are soft in pictures that were made bigger or smaller.
            let inner = top + px(3.0)..y - px(3.0);
            let side = inner.clone().all(|y| yellow(x + thick - 1, y, 28));
            let line = |y: usize| (x..x + long).filter(|&x| frame(x, y)).count() * 20 > long * 17;
            if side && (top.saturating_sub(1)..inner.start).any(line) && (inner.end..(y + 1).min(h)).any(line) {
                found.push((x, top));
            }
        }
    }
    found.sort_unstable_by_key(|f| f.1);
    found.iter().map(|f| (f.0 as f32 / scale, f.1 as f32 / scale)).collect()
}

struct Row {
    x: f32,
    y: f32,
    first: Time,
    last: Time,
    counted: bool,
}

/// Remembers which rows were counted.
#[derive(Default)]
pub struct Counter {
    rows: Vec<Row>,
}

impl Counter {
    /// When new kills happened. A row counts once it was seen twice. New ones
    /// come in below the others, and only ever move up.
    pub fn feed(&mut self, rows: &[(f32, f32)], at: Time) -> Vec<Time> {
        self.rows.retain(|r| at - r.last < GONE);
        let mut new = Vec::new();
        for &(x, y) in rows {
            // Every row is only one of those in the picture.
            match self.rows.iter_mut().find(|r| r.last < at && (r.x - x).abs() < 6.0 && y < r.y + 4.0) {
                Some(r) => {
                    (r.y, r.last) = (y, at);
                    if !std::mem::replace(&mut r.counted, true) {
                        new.push(r.first);
                    }
                }
                None => self.rows.push(Row { x, y, first: at, last: at, counted: false }),
            }
        }
        new
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const YELLOW: [u8; 3] = [119, 235, 231];
    const GREEN: [u8; 3] = [163, 192, 102];
    const RED: [u8; 3] = [84, 91, 239];
    const FACE: [u8; 3] = [60, 80, 130];

    /// The part of the screen, `scale` times as big as at 1080p.
    struct Screen(Vec<u8>, usize, usize, f32);

    impl Screen {
        fn new(scale: f32) -> Self {
            let (w, h) = ((740.0 * scale).round() as usize, (330.0 * scale).round() as usize);
            // Yellow light behind the feed.
            Self((0..w * h).flat_map(|i| [130 + (i % 9) as u8, 232, 251, 255]).collect(), w, h, scale)
        }

        fn fill(&mut self, x: f32, y: f32, w: f32, h: f32, color: [u8; 3]) {
            let at = |v: f32| (v * self.3).round() as usize;
            for y in at(y)..at(y + h) {
                for x in at(x)..at(x + w).min(self.1) {
                    self.0[(y * self.1 + x) * 4..][..3].copy_from_slice(&color);
                }
            }
        }

        fn row(self, place: usize, x: f32, kill: bool) -> Self {
            self.row_of(place, x, kill, 10.0)
        }

        /// `gap` is what the portrait leaves free at the end.
        fn row_of(mut self, place: usize, x: f32, kill: bool, gap: f32) -> Self {
            let y = 6.0 + 39.0 * place as f32;
            let end = 740.0;
            self.fill(x, y, end - x, 34.0, if kill { GREEN } else { RED });
            if kill {
                self.fill(x, y, 70.0, 34.0, YELLOW);
                self.fill(x + gap, y + 2.0, 70.0 - gap, 30.0, FACE);
                self.fill(end - 100.0, y, 100.0, 34.0, RED);
            } else {
                self.fill(end - 60.0, y, 60.0, 34.0, YELLOW);
                self.fill(end - 50.0, y + 2.0, 40.0, 30.0, FACE);
            }
            self
        }

        fn rows(&self) -> Vec<(f32, f32)> {
            rows(&self.0, (self.1 as u32, self.2 as u32))
        }
    }

    #[test]
    fn finds_kills_but_not_deaths() {
        for scale in [2.0 / 3.0, 1.0, 4.0 / 3.0, 2.0] {
            let found = Screen::new(scale).row(0, 300.0, false).row(1, 357.0, true).row(3, 210.0, true).rows();
            assert_eq!(found.len(), 2, "{scale}: {found:?}");
            for (f, (x, y)) in found.iter().zip([(357.0, 45.0), (210.0, 123.0)]) {
                assert!((f.0 - x).abs() < 1.5 && (f.1 - y).abs() < 1.5, "{scale}: {found:?}");
            }
        }
    }

    #[test]
    fn finds_portraits_that_fill_their_end() {
        // Yoru's does.
        for scale in [2.0 / 3.0, 1.0, 4.0 / 3.0, 2.0] {
            let found = Screen::new(scale).row_of(1, 357.0, true, 2.0).row_of(2, 300.0, false, 2.0).rows();
            assert_eq!(found.len(), 1, "{scale}: {found:?}");
        }
    }

    #[test]
    fn counts_every_row_once() {
        let mut c = Counter::default();
        let t = |tenths: i64| tenths * SECOND / 10;
        let mut feed = |rows: &[(f32, f32)], at| c.feed(rows, t(at));
        assert_eq!((feed(&[(357.0, 45.0)], 0), feed(&[(357.0, 45.0)], 3)), (vec![], vec![t(0)]));
        // Moves up, then one with a name of the same length comes in.
        let two = [(357.0, 6.0), (357.5, 45.0)];
        assert_eq!((feed(&two[..1], 6), feed(&two, 9), feed(&two, 12)), (vec![], vec![], vec![t(9)]));
        // The older one goes away.
        assert_eq!((feed(&two[..1], 15), feed(&two[..1], 18)), (vec![], vec![]));
        // Behind something for a moment, then the same enemy a round later.
        assert_eq!((feed(&[], 20), feed(&two[..1], 30)), (vec![], vec![]));
        assert_eq!((feed(&two[..1], 90), feed(&two[..1], 93)), (vec![], vec![t(90)]));
        // Too short to be sure.
        assert_eq!((feed(&[(100.0, 6.0)], 200), feed(&[], 203), feed(&[], 240)), (vec![], vec![], vec![]));
    }

    #[test]
    fn fits_every_screen() {
        assert_eq!(part((1920, 1080)), PART);
        assert_eq!(part((2560, 1440)), (1546, 120, 987, 440));
        assert_eq!(part((3440, 1440)), (2426, 120, 987, 440));
        assert_eq!(part((1568, 1080)), (808, 90, 740, 330));
        assert_eq!(part((1280, 960)), (604, 80, 658, 293));
        for size in [(1, 1), (640, 480), (1280, 960), (1920, 1200), (3840, 2160), (400, 3000)] {
            let (x, y, w, h) = part(size);
            assert!(x + w <= size.0 && y + h <= size.1, "{size:?}");
        }
        // Too small to see anything, but no trouble either.
        for size in [(0, 0), (1, 1), (20, 9), (740, 20)] {
            assert!(rows(&vec![200; (size.0 * size.1 * 4) as usize], size).is_empty());
        }
    }
}
