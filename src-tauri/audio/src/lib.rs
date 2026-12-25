//! Bareline's audio backend. Knows nothing about the UI.

pub mod detour;
pub mod dsp;
pub mod hub;
mod io;
pub mod link;
pub mod mixer;
pub mod monitor;
pub mod resample;
pub mod settings;
pub mod sort;
pub mod tap;
pub mod vst;
pub mod win;

pub use hub::{guard, Hub, World};
pub use io::flush_denormals;
pub use monitor::Monitor;

/// Call once at start-up. See `hub::shutting_down`.
pub fn watch_for_shutdown() {
    win::shutdown::on_shutdown(hub::shutting_down);
}
