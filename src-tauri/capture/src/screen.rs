//! Pictures of one window or screen, from Windows' own capture.

use crate::gpu::Gpu;
use std::sync::Once;
use windows::Foundation::TimeSpan;
use windows::Graphics::Capture::*;
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D11::{ID3D11Texture2D, D3D11_TEXTURE2D_DESC};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::LibraryLoader::LoadLibraryW;
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows_core::{factory, w, Interface, Result};

const FORMAT: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;

pub enum Target {
    Window(isize),
    Screen(isize),
}

pub struct Picture {
    pub texture: ID3D11Texture2D,
    pub size: (u32, u32),
    /// Windows reuses the texture once this is gone.
    _frame: Direct3D11CaptureFrame,
}

pub struct Screen {
    device: IDirect3DDevice,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    size: SizeInt32,
}

impl Screen {
    pub fn open(gpu: &Gpu, target: &Target, fps: u32) -> Result<Self> {
        unsafe {
            // Windows may unload this while a thread of its own still runs in
            // it, which crashes. Holding on to it prevents that.
            static HOLD: Once = Once::new();
            HOLD.call_once(|| {
                let _ = LoadLibraryW(w!("GraphicsCapture.dll"));
            });
            let make = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
            let item: GraphicsCaptureItem = match *target {
                Target::Window(h) => make.CreateForWindow(HWND(h as _))?,
                Target::Screen(h) => make.CreateForMonitor(HMONITOR(h as _))?,
            };
            let size = item.Size()?;
            let device: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&gpu.device.cast::<IDXGIDevice>()?)?.cast()?;
            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&device, FORMAT, 3, size)?;
            let session = pool.CreateCaptureSession(&item)?;
            // Older versions of Windows lack some of these.
            let _ = session.SetIsBorderRequired(false);
            let _ = session.SetIsCursorCaptureEnabled(false);
            // Spares the graphics card copies of pictures we'd skip anyway.
            let _ = session.SetMinUpdateInterval(TimeSpan { Duration: 10_000_000 / fps as i64 * 3 / 4 });
            session.StartCapture()?;
            Ok(Self { device, pool, session, size })
        }
    }

    /// The newest picture, if there is a new one.
    pub fn newest(&mut self) -> Result<Option<Picture>> {
        let mut newest = None;
        while let Ok(frame) = self.pool.TryGetNextFrame() {
            newest = Some(frame);
        }
        let Some(frame) = newest else { return Ok(None) };
        let size = frame.ContentSize()?;
        if size != self.size {
            // Pictures are cut off at the old size, so skip to the next one.
            drop(frame);
            if size.Width > 0 && size.Height > 0 {
                self.size = size;
                self.pool.Recreate(&self.device, FORMAT, 3, size)?;
            }
            return Ok(None);
        }
        let texture: ID3D11Texture2D = unsafe { frame.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()? };
        let mut real = D3D11_TEXTURE2D_DESC::default();
        unsafe { texture.GetDesc(&mut real) };
        if (real.Width as i32) < size.Width || (real.Height as i32) < size.Height {
            // While a window changes size, a picture can still be smaller than
            // Windows says, and that would end the video.
            drop(frame);
            self.pool.Recreate(&self.device, FORMAT, 3, size)?;
            return Ok(None);
        }
        Ok(Some(Picture { texture, size: (size.Width as u32, size.Height as u32), _frame: frame }))
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}
