//! Windows saves an app's volume at the moment its sound closes and uses it
//! again next time. If that happens while we have the app turned down, the
//! saved value has to be put right or the app would stay silent without us.

use crate::io::is_marked;
use super::registry::{Key, HKEY_CURRENT_USER};
use windows_core::Result;

const STORE: &str = r"Software\Microsoft\Internet Explorer\LowRegistry\Audio\PolicyConfig\PropertyStore";
/// Volume of each speaker, as f32s after a header.
const SPEAKERS: &str = "4";

/// Changes every saved speaker volume that we set to full, and says how many
/// apps had one.
pub fn reset() -> Result<usize> {
    let store = Key::read(HKEY_CURRENT_USER, STORE)?;
    let mut fixed = 0;
    for app in store.children() {
        let Ok(app) = Key::read(store.handle(), &app) else { continue };
        for group in app.children() {
            let Ok(key) = Key::edit(app.handle(), &group) else { continue };
            let Some(mut value) = key.get(SPEAKERS) else { continue };
            if patch(&mut value.data) {
                fixed += key.set(SPEAKERS, &value).is_ok() as usize;
            }
        }
    }
    Ok(fixed)
}

fn patch(data: &mut [u8]) -> bool {
    let mut hit = false;
    for word in data.chunks_exact_mut(4) {
        if is_marked(f32::from_le_bytes([word[0], word[1], word[2], word[3]])) {
            word.copy_from_slice(&1f32.to_le_bytes());
            hit = true;
        }
    }
    hit
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_touches_our_own_number() {
        let q = crate::io::QUIET;
        let words = |v: &[f32]| v.iter().flat_map(|f| f.to_le_bytes()).collect::<Vec<u8>>();
        let mut ours = words(&[0.0, q, crate::io::marked(0.3)]);
        assert!(super::patch(&mut ours));
        assert_eq!(ours, words(&[0.0, 1.0, 1.0]));
        let mut theirs = words(&[0.5, 1e-4, 0.0]);
        assert!(!super::patch(&mut theirs));
        assert_eq!(theirs, words(&[0.5, 1e-4, 0.0]));
    }
}
