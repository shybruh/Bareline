//! Two short notes: up for on, down for off.

use windows::core::PCWSTR;
use windows::Win32::Media::Audio::*;

pub type Notes = [f32; 2];
pub const MIC: Notes = [660.0, 880.0];
pub const RECORD: Notes = [440.0, 660.0];

const RATE: u32 = 48_000;
const EACH: usize = RATE as usize / 11;

fn wav([low, high]: Notes, up: bool) -> Vec<u8> {
    let notes = if up { [low, high] } else { [high, low] };
    let size = (notes.len() * EACH * 2) as u32;
    let mut out = Vec::new();
    out.extend(b"RIFF");
    out.extend((36 + size).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    // Bare samples, one channel, 16 bits.
    out.extend([1, 0, 1, 0]);
    out.extend(RATE.to_le_bytes());
    out.extend((RATE * 2).to_le_bytes());
    out.extend([2, 0, 16, 0]);
    out.extend(b"data");
    out.extend(size.to_le_bytes());
    for note in notes {
        for i in 0..EACH {
            let at = i as f32 / EACH as f32;
            let shape = (at * 40.0).min(1.0) * (1.0 - at).powi(2);
            let v = (i as f32 / RATE as f32 * note * std::f32::consts::TAU).sin() * shape * 0.15;
            out.extend(((v * 32_767.0) as i16).to_le_bytes());
        }
    }
    out
}

/// Returns after it has played.
pub fn play(notes: Notes, up: bool) {
    let wav = wav(notes, up);
    // Counts as a Windows sound, so it doesn't show up as an app.
    let how = SND_MEMORY | SND_SYNC | SND_NODEFAULT | SND_SYSTEM;
    let _ = unsafe { PlaySoundW(PCWSTR(wav.as_ptr() as _), None, how) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_a_short_quiet_wav() {
        let w = wav(MIC, true);
        assert_eq!(w.len(), 44 + 4 * EACH);
        assert_eq!(u32::from_le_bytes(w[4..8].try_into().unwrap()) as usize, w.len() - 8);
        let loudest = w[44..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]).unsigned_abs()).max().unwrap();
        assert!((1000..5000).contains(&loudest), "{loudest}");
    }
}
