//! VST2 and VST3 plugins.
//!
//! Everything except the sound itself happens on one thread with a message
//! loop, because that is what plugins expect. The audio threads reach a plugin
//! through a numbered slot.

mod crash;
mod host;
pub mod kind;
pub mod scan;
pub mod vst2;
pub mod vst3;
mod window;

pub use host::{Info, Plugins, Status, Want};

use crate::dsp::Frame;
use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::*};
use windows::Win32::Foundation::HWND;

/// The half of a plugin that makes sound.
pub trait Processor: Send {
    /// Works in place, at most `BLOCK` frames.
    fn process(&mut self, block: &mut [Frame]);
}

/// The half with the window and the settings. Never leaves its thread.
pub trait Instance {
    /// Can be taken once.
    fn processor(&mut self) -> Option<Box<dyn Processor>>;
    fn state(&self) -> Vec<u8>;
    /// Shows the plugin's own controls inside `parent` and says how big they are.
    fn open(&mut self, parent: HWND) -> Option<(i32, i32)>;
    fn close(&mut self);
    /// Called about 30 times a second.
    fn idle(&mut self);
    fn can_resize(&self) -> bool {
        false
    }
    /// The user dragged the window; answers with the size the plugin wants.
    fn resize(&mut self, w: i32, _h: i32) -> (i32, i32) {
        (w, _h)
    }
    /// A size the plugin asked for by itself.
    fn wanted_size(&self) -> Option<(i32, i32)> {
        None
    }
    /// Has a setting changed since the last call?
    fn take_dirty(&self) -> bool;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The file is gone or isn't a plugin.
    Missing,
    /// It makes sound of its own instead of changing sound.
    Instrument,
    Refused,
}

pub fn load(path: &str, state: Option<&[u8]>) -> Result<Box<dyn Instance>, Failure> {
    if path.to_lowercase().ends_with(".vst3") {
        Ok(Box::new(vst3::Vst3::load(path, state)?))
    } else {
        Ok(Box::new(vst2::Vst2::load(path, state)?))
    }
}

struct Slot {
    busy: AtomicBool,
    what: UnsafeCell<Option<Box<dyn Processor>>>,
}

// `what` is only touched by whoever set `busy`.
unsafe impl Sync for Slot {}

const SLOTS: usize = 128;
static ALL: [Slot; SLOTS] = [const { Slot { busy: AtomicBool::new(false), what: UnsafeCell::new(None) } }; SLOTS];
static NEXT: AtomicUsize = AtomicUsize::new(0);

impl Slot {
    fn try_with<T>(&self, f: impl FnOnce(&mut Option<Box<dyn Processor>>) -> T) -> Option<T> {
        if self.busy.swap(true, Acquire) {
            return None;
        }
        let out = f(unsafe { &mut *self.what.get() });
        self.busy.store(false, Release);
        Some(out)
    }

    fn with<T>(&self, f: impl FnOnce(&mut Option<Box<dyn Processor>>) -> T) -> T {
        while self.busy.swap(true, Acquire) {
            std::thread::yield_now();
        }
        let out = f(unsafe { &mut *self.what.get() });
        self.busy.store(false, Release);
        out
    }
}

/// Puts a plugin where the audio threads can find it. 0 means there is no room.
pub fn plug_in(p: Box<dyn Processor>) -> u8 {
    let mut p = Some(p);
    for _ in 1..SLOTS {
        // Going round means an old number isn't reused right away.
        let i = NEXT.fetch_add(1, Relaxed) % (SLOTS - 1) + 1;
        ALL[i].with(|s| {
            if s.is_none() {
                *s = p.take();
            }
        });
        if p.is_none() {
            return i as u8;
        }
    }
    0
}

/// Afterwards no audio thread is using it any more.
pub fn unplug(slot: u8) {
    drop(ALL[slot as usize % SLOTS].with(Option::take));
}

/// Never waits. False if there was nothing to run, and `block` is unchanged.
pub fn process(slot: u8, block: &mut [Frame]) -> bool {
    slot != 0
        && ALL[slot as usize % SLOTS].try_with(|s| s.as_mut().map(|p| p.process(block)).is_some()).unwrap_or(false)
}
