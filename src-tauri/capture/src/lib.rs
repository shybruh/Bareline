//! Records a game with Windows' own screen capture and the graphics card's
//! video encoder. Nothing is loaded into the game.

pub mod aac;
pub mod encoder;
pub mod export;
pub mod game;
pub mod gpu;
pub mod mp4;
pub mod overwatch;
pub mod reader;
pub mod replay;
pub mod screen;
pub mod sound;
pub mod tape;
pub mod valorant;
pub mod watch;

/// Points in time are in 100 ns steps on Windows' performance clock, which
/// captured frames also use.
pub type Time = i64;
pub const SECOND: Time = 10_000_000;

pub fn now() -> Time {
    bareline_audio::tap::now()
}
