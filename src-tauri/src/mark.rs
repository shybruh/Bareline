//! The logo, drawn at the size it is shown at. Scaling a picture of it down to
//! 16 pixels would blur the bars. The files in `icons` look the same.

use bareline_audio::win::registry::{Key, HKEY_CURRENT_USER};
use tauri::image::Image;
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSMICON};

const THEME: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
pub const LIGHT: [u8; 3] = [0xf0, 0xf3, 0xf5];
const DARK: [u8; 3] = [0x0b, 0x0f, 0x11];
const RED: [u8; 3] = [240, 50, 60];
/// How long the bars are, in 16ths of the width. No colour is as the text.
const BARS: [(f32, Option<[u8; 3]>); 5] = [
    (9.0, None),
    (11.0, Some([0xff, 0x8f, 0x57])),
    (7.0, Some([0x5c, 0xb0, 0xee])),
    (12.0, Some([0x6f, 0xd0, 0x96])),
    (10.0, None),
];

/// In pixels, what the tray wants.
pub fn small() -> u32 {
    unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16) as u32
}

/// For the taskbar as it is now. `dot` is for while recording.
pub fn now(size: u32, dot: bool) -> Image<'static> {
    let light = Key::read(HKEY_CURRENT_USER, THEME).ok().and_then(|k| k.get("SystemUsesLightTheme"));
    let light = light.is_some_and(|v| v.data.first().is_some_and(|b| *b != 0));
    Image::new_owned(draw(size, if light { DARK } else { LIGHT }, dot), size, size)
}

/// Red, green, blue and how much it covers, for each pixel.
pub fn draw(size: u32, text: [u8; 3], dot: bool) -> Vec<u8> {
    let n = size as f32;
    // Whole pixels keep the edges sharp.
    let bar = (n / 8.0).round().max(1.0);
    let gap = (n / 16.0).round().max(1.0);
    let top = ((n - 5.0 * bar - 4.0 * gap) / 2.0).floor();
    let left = (n / 8.0).round();
    let r = bar / 2.0;
    let dot_r = n * 0.25;
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
            let mut colour = text;
            let mut cover = 0f32;
            for (i, (wide, own)) in BARS.iter().enumerate() {
                let middle = top + i as f32 * (bar + gap) + r;
                let end = left + (wide * n / 16.0).round() - r;
                let far = (x - x.clamp(left + r, end)).hypot(y - middle);
                let c = (r - far + 0.5).clamp(0.0, 1.0);
                if c > cover {
                    (colour, cover) = (own.unwrap_or(text), c);
                }
            }
            if dot {
                let far = (x - n + dot_r).hypot(y - n + dot_r);
                let on = (dot_r - far + 0.5).clamp(0.0, 1.0);
                if on > 0.0 {
                    (colour, cover) = (RED, on);
                } else if far < dot_r * 1.25 + 0.5 {
                    // Keeps it apart from the bars.
                    cover = 0.0;
                }
            }
            rgba.extend([colour[0], colour[1], colour[2], (cover * 255.0).round() as u8]);
        }
    }
    rgba
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stays_sharp_and_inside_at_every_size() {
        for size in [16, 20, 24, 28, 32, 40, 48, 64] {
            let rgba = draw(size, LIGHT, false);
            // Down a line that crosses all bars there is only on and off.
            let x = size / 3;
            let on: Vec<bool> = (0..size)
                .map(|y| match rgba[((y * size + x) * 4 + 3) as usize] {
                    255 => true,
                    0 => false,
                    a => panic!("{a} at {y} of {size}"),
                })
                .collect();
            let bars = on.iter().zip(&on[1..]).filter(|(a, b)| !**a && **b).count() + on[0] as usize;
            assert_eq!(bars, 5, "size {size}");
        }
        let dotted = draw(16, LIGHT, true);
        assert_eq!(dotted[(12 * 16 + 12) * 4..][..4], [240, 50, 60, 255]);
    }

    #[test]
    #[ignore = "writes pictures to look at"]
    fn pictures() {
        for size in [16, 20, 24, 32, 256] {
            for (name, text, dot) in [("dark", LIGHT, false), ("light", DARK, false), ("dot", LIGHT, true)] {
                std::fs::write(format!("target/mark-{name}-{size}.rgba"), draw(size, text, dot)).unwrap();
            }
        }
        for size in [48, 64, 128, 512] {
            std::fs::write(format!("target/mark-dark-{size}.rgba"), draw(size, LIGHT, false)).unwrap();
        }
    }
}
