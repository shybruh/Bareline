//! Looks for the user's own kills in pictures of games that don't tell.

use crate::gpu::Gpu;
use crate::{overwatch, valorant, Time, SECOND};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::DXGI_ERROR_WAS_STILL_DRAWING;
use windows_core::Result;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Game {
    Overwatch,
    Valorant,
}

impl Game {
    /// Which part of the screen to look at: left, top, width and height.
    pub fn part(self, size: (u32, u32)) -> (u32, u32, u32, u32) {
        match self {
            Self::Overwatch => overwatch::part(size),
            Self::Valorant => valorant::part(size),
        }
    }
}

/// Finds new kills in one picture after the other.
#[derive(Default)]
pub struct Counter {
    overwatch: overwatch::Counter,
    valorant: valorant::Counter,
}

impl Counter {
    /// When new kills happened.
    pub fn feed(&mut self, (game, pixels, size, at): Seen) -> Vec<Time> {
        match game {
            Game::Overwatch => self.overwatch.feed(&overwatch::Look::new(&pixels, size), at),
            Game::Valorant => self.valorant.feed(&valorant::rows(&pixels, size), at),
        }
    }
}

/// Copies the part with the kills off the graphics card now and then, without
/// waiting for it.
#[derive(Default)]
pub struct Watch {
    copy: Option<(ID3D11Texture2D, (u32, u32))>,
    /// When the picture that is on its way was shown.
    coming: Option<(Game, Time)>,
    last: Time,
}

/// Pixels of the part with the kills, its size, and when it was shown.
pub type Seen = (Game, Vec<u8>, (u32, u32), Time);

impl Watch {
    /// Call for every picture. Kills are shown for seconds, so few are enough.
    pub fn picture(&mut self, gpu: &Gpu, game: Game, picture: &ID3D11Texture2D, size: (u32, u32), at: Time) -> Result<()> {
        if self.coming.is_some() || at - self.last < SECOND / 4 {
            return Ok(());
        }
        let (x, y, w, h) = game.part(size);
        if w == 0 || h == 0 {
            return Ok(());
        }
        if self.copy.as_ref().is_none_or(|c| c.1 != (w, h)) {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_STAGING,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                ..Default::default()
            };
            let mut texture = None;
            unsafe { gpu.device.CreateTexture2D(&desc, None, Some(&mut texture))? };
            self.copy = texture.map(|t| (t, (w, h)));
        }
        let Some((copy, _)) = &self.copy else { return Ok(()) };
        let area = D3D11_BOX { left: x, top: y, front: 0, right: x + w, bottom: y + h, back: 1 };
        unsafe { gpu.context.CopySubresourceRegion(copy, 0, 0, 0, 0, picture, 0, Some(&area)) };
        (self.coming, self.last) = (Some((game, at)), at);
        Ok(())
    }

    /// The pixels, once they are here.
    pub fn take(&mut self, gpu: &Gpu) -> Option<Seen> {
        let (game, at) = self.coming?;
        let (copy, (w, h)) = self.copy.as_ref()?;
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            match gpu.context.Map(copy, 0, D3D11_MAP_READ, D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32, Some(&mut map)) {
                Ok(()) => {}
                Err(e) if e.code() == DXGI_ERROR_WAS_STILL_DRAWING => return None,
                Err(_) => {
                    self.coming = None;
                    return None;
                }
            }
            let line = *w as usize * 4;
            let mut pixels = Vec::with_capacity(line * *h as usize);
            for y in 0..*h as usize {
                pixels.extend_from_slice(std::slice::from_raw_parts((map.pData as *const u8).add(y * map.RowPitch as usize), line));
            }
            gpu.context.Unmap(copy, 0);
            self.coming = None;
            Some((game, pixels, (*w, *h), at))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gets_the_right_part_off_the_graphics_card() {
        // None on some machines that only build.
        let Ok(gpu) = Gpu::new(false) else { return };
        let (w, h) = (1280u32, 720u32);
        let all: Vec<u8> = (0..w * h).flat_map(|i| [(i % w % 251) as u8, (i / w % 241) as u8, 7, 255]).collect();
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            ..Default::default()
        };
        let data = D3D11_SUBRESOURCE_DATA { pSysMem: all.as_ptr() as _, SysMemPitch: w * 4, SysMemSlicePitch: 0 };
        let mut texture = None;
        unsafe { gpu.device.CreateTexture2D(&desc, Some(&data), Some(&mut texture)).unwrap() };
        let texture = texture.unwrap();
        let mut watch = Watch::default();
        watch.picture(&gpu, Game::Valorant, &texture, (w, h), SECOND).unwrap();
        unsafe { gpu.context.Flush() };
        let (game, pixels, size, at) = (0..500)
            .find_map(|_| {
                std::thread::sleep(std::time::Duration::from_millis(2));
                watch.take(&gpu)
            })
            .unwrap();
        let (x, y, pw, ph) = game.part((w, h));
        assert_eq!((size, at), ((pw, ph), SECOND));
        let last = ((y + ph - 1) * w + x + pw - 1) as usize * 4;
        assert_eq!(pixels[..4], all[((y * w + x) * 4) as usize..][..4]);
        assert_eq!(pixels[pixels.len() - 4..], all[last..][..4]);
        // Not again right away.
        watch.picture(&gpu, Game::Valorant, &texture, (w, h), SECOND + 1).unwrap();
        assert!(watch.coming.is_none());
    }
}
