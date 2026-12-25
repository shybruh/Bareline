//! Short sounds that say a hotkey worked.

use windows::core::PCWSTR;
use windows::Win32::Media::Audio::*;

pub struct Sound(&'static [u8]);

pub const CLIP: Sound = Sound(include_bytes!("../sounds/clip.wav"));
pub const RECORD_ON: Sound = Sound(include_bytes!("../sounds/record-on.wav"));
pub const RECORD_OFF: Sound = Sound(include_bytes!("../sounds/record-off.wav"));
pub const MIC_ON: Sound = Sound(include_bytes!("../sounds/mic-on.wav"));
pub const MIC_MUTED: Sound = Sound(include_bytes!("../sounds/mic-muted.wav"));

/// Doesn't wait. A sound that is still playing makes way for the new one.
pub fn play(sound: Sound) {
    // Counts as a Windows sound, so it doesn't show up as an app.
    let how = SND_MEMORY | SND_ASYNC | SND_NODEFAULT | SND_SYSTEM;
    let _ = unsafe { PlaySoundW(PCWSTR(sound.0.as_ptr() as _), None, how) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn are_short_and_not_too_loud() {
        for Sound(w) in [CLIP, RECORD_ON, RECORD_OFF, MIC_ON, MIC_MUTED] {
            assert!(w.starts_with(b"RIFF") && &w[36..40] == b"data");
            // Bare samples, two channels, 48 kHz, 16 bits.
            assert_eq!(w[20..28], [1, 0, 2, 0, 0x80, 0xbb, 0, 0]);
            assert_eq!(w[34], 16);
            assert!(w.len() < 48_000 * 4);
            let loudest = w[44..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]).unsigned_abs()).max().unwrap();
            assert!((4000..9000).contains(&loudest), "{loudest}");
        }
    }
}
