//! Thin wrappers over the Windows audio APIs.

pub mod devices;
pub mod effect;
pub mod news;
pub mod process;
pub mod registry;
pub mod saved;
pub mod sessions;
pub mod shutdown;
pub mod stream;

use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

pub use windows_core::Result;

/// Every stream in Bareline is 48 kHz stereo f32. Windows converts at the edges.
pub const RATE: u32 = 48_000;

/// Must run once on each thread that uses this module.
pub fn init_thread() {
    // Fails harmlessly if the thread is already initialised.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}
