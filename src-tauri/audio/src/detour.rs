//! Runs the mic's effects here instead of inside Windows, for chains with
//! plugins in them. The mic effect falls back to its own copy of the built-in
//! effects whenever this isn't keeping up or isn't there.

use crate::dsp::{Rack, BLOCK};
use crate::link::{self, Link, Shared, RING};
use crate::settings::Chain;
use crate::win::process::audio_priority;
use rtrb::{Producer, RingBuffer};
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub struct Detour {
    settings: Producer<Chain>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Detour {
    pub fn start(link: Arc<Link>, chain: &Chain) -> Self {
        let (settings, mut inbox) = RingBuffer::<Chain>::new(64);
        let stop = Arc::new(AtomicBool::new(false));
        let (chain, stopped) = (*chain, stop.clone());
        let thread = thread::Builder::new()
            .name("mic plugins".into())
            .spawn(move || {
                audio_priority();
                crate::flush_denormals();
                let mut rack = Rack::default();
                rack.set(&chain);
                let m = link.shared();
                let mut at = m.sent.load(Acquire);
                m.done.store(at, Release);
                m.detour.store(1, Release);
                while !stopped.load(Relaxed) {
                    while let Ok(c) = inbox.pop() {
                        rack.set(&c);
                    }
                    let waiting = m.sent.load(Acquire).wrapping_sub(at) as usize;
                    if waiting == 0 {
                        thread::sleep(Duration::from_millis(1));
                    } else if waiting > RING / 2 {
                        // Hopelessly behind. Start over from now.
                        at = at.wrapping_add(waiting as u32);
                        m.done.store(at, Release);
                    } else {
                        let mut block = [[0.0; 2]; BLOCK];
                        let block = &mut block[..waiting.min(BLOCK)];
                        Shared::take(&m.raw, at, block);
                        link::run(&mut rack, block, Some(m));
                        Shared::put(&m.cooked, at, block);
                        at = at.wrapping_add(block.len() as u32);
                        m.done.store(at, Release);
                    }
                }
                m.detour.store(0, Release);
            })
            .ok();
        Self { settings, stop, thread }
    }

    pub fn set(&mut self, chain: &Chain) {
        // Only full if the thread is stuck; the next change gets through.
        let _ = self.settings.push(*chain);
    }
}

impl Drop for Detour {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
