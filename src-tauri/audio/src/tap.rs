//! Hands the sound of every channel to a recording, before the faders, so
//! turning the game down doesn't turn it down in a clip.

use crate::dsp::Frame;
use crate::settings::CHANNELS;
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

/// The same moment on every channel.
#[derive(Clone, Copy)]
pub struct Moment {
    /// When it was heard, in 100 ns steps on Windows' performance clock.
    pub at: i64,
    pub sound: [Frame; CHANNELS],
}

/// Two seconds.
const ROOM: usize = 96_000;
/// Sound has waited this long by the time it is mixed.
const WAIT: i64 = 250_000;

pub fn now() -> i64 {
    let (mut t, mut f) = (0, 0);
    unsafe {
        let _ = QueryPerformanceCounter(&mut t);
        let _ = QueryPerformanceFrequency(&mut f);
    }
    (t as i128 * 10_000_000 / f.max(1) as i128) as i64
}

pub struct Tap {
    on: Arc<AtomicBool>,
    tx: Producer<Moment>,
}

/// The recording's end.
pub struct Listen {
    on: Arc<AtomicBool>,
    pub rx: Consumer<Moment>,
    /// Told when a recording starts or ends.
    pub(crate) wake: Option<Sender<()>>,
}

pub fn tap() -> (Tap, Listen) {
    let (tx, rx) = RingBuffer::new(ROOM);
    let on = Arc::new(AtomicBool::new(false));
    (Tap { on: on.clone(), tx }, Listen { on, rx, wake: None })
}

impl Listen {
    pub(crate) fn flag(&self) -> Arc<AtomicBool> {
        self.on.clone()
    }

    pub fn listen(&self, on: bool) {
        self.on.store(on, Release);
        if let Some(wake) = &self.wake {
            let _ = wake.send(());
        }
    }
}

impl Tap {
    pub fn on(&self) -> bool {
        self.on.load(Acquire)
    }

    pub fn put(&mut self, sound: &[[Frame; CHANNELS]]) {
        let at = now() - WAIT;
        for (i, s) in sound.iter().enumerate() {
            let _ = self.tx.push(Moment { at: at + i as i64 * 10_000_000 / 48_000, sound: *s });
        }
    }
}
