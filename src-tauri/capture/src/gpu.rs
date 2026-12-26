//! The graphics device, and turning captured pictures into what video
//! encoders take.

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows_core::{Interface, Result};

pub struct Gpu {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
}

impl Gpu {
    /// `urgent` goes before the game.
    pub fn new(urgent: bool) -> Result<Self> {
        unsafe {
            let (mut device, mut context) = (None, None);
            let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                Default::default(),
                flags,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let (device, context) = (device.unwrap(), context.unwrap());
            // The encoder uses the device from threads of its own.
            let _ = device.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
            // Our work is tiny, and late if it waits behind a busy game.
            if urgent {
                let _ = device.cast::<IDXGIDevice>()?.SetGPUThreadPriority(7);
            }
            Ok(Self { device, context })
        }
    }

    /// The graphics card and its driver, to tell problems apart.
    pub fn name(&self) -> String {
        let read = || unsafe {
            let card = self.device.cast::<IDXGIDevice>()?.GetAdapter()?;
            let text = card.GetDesc()?.Description;
            let len = text.iter().position(|c| *c == 0).unwrap_or(text.len());
            let name = String::from_utf16_lossy(&text[..len]).trim().to_owned();
            Result::Ok(match card.CheckInterfaceSupport(&IDXGIDevice::IID) {
                Ok(v) => format!("{name}, driver {}.{}.{}.{}", v >> 48 & 0xffff, v >> 32 & 0xffff, v >> 16 & 0xffff, v & 0xffff),
                Err(_) => name,
            })
        };
        read().unwrap_or_else(|_| "unknown graphics card".into())
    }
}

/// How many pictures may be on their way through the encoder.
pub const IN_FLIGHT: usize = 6;
/// How many more may wait for it when it is busy.
pub const QUEUE: usize = 8;

/// What the pictures going in look like.
pub const SCREEN: DXGI_COLOR_SPACE_TYPE = DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709;
pub const VIDEO: DXGI_COLOR_SPACE_TYPE = DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709;

/// Scales pictures to the video's size and changes them to NV12. Pictures of
/// another shape get black bars.
pub struct Scaler {
    video: ID3D11VideoDevice,
    context: ID3D11VideoContext1,
    list: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    source: (u32, u32),
    out: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
    next: usize,
}

impl Scaler {
    pub fn new(gpu: &Gpu, source: (u32, u32), size: (u32, u32), fps: u32, colors: DXGI_COLOR_SPACE_TYPE) -> Result<Self> {
        unsafe {
            let video: ID3D11VideoDevice = gpu.device.cast()?;
            let context: ID3D11VideoContext1 = gpu.context.cast()?;
            let rate = DXGI_RATIONAL { Numerator: fps, Denominator: 1 };
            let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: rate,
                InputWidth: source.0,
                InputHeight: source.1,
                OutputFrameRate: rate,
                OutputWidth: size.0,
                OutputHeight: size.1,
                Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
            };
            let list = video.CreateVideoProcessorEnumerator(&desc)?;
            let processor = video.CreateVideoProcessor(&list, 0)?;
            context.VideoProcessorSetStreamColorSpace1(&processor, 0, colors);
            context.VideoProcessorSetOutputColorSpace1(&processor, VIDEO);
            context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            let fit = (size.0 as f64 / source.0 as f64).min(size.1 as f64 / source.1 as f64);
            let part = |a: u32, b: u32| ((a as f64 * fit).round() as i32).min(b as i32);
            let (w, h) = (part(source.0, size.0), part(source.1, size.1));
            let (x, y) = ((size.0 as i32 - w) / 2, (size.1 as i32 - h) / 2);
            context.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&RECT { left: x, top: y, right: x + w, bottom: y + h }));

            let mut out = Vec::new();
            // Two spare, for the one being drawn and the one shown again.
            for _ in 0..IN_FLIGHT + QUEUE + 2 {
                let desc = D3D11_TEXTURE2D_DESC {
                    Width: size.0,
                    Height: size.1,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_NV12,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_VIDEO_ENCODER.0) as u32,
                    ..Default::default()
                };
                let mut texture = None;
                gpu.device.CreateTexture2D(&desc, None, Some(&mut texture))?;
                let texture = texture.unwrap();
                let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC { ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D, ..Default::default() };
                let mut view = None;
                video.CreateVideoProcessorOutputView(&texture, &list, &desc, Some(&mut view))?;
                out.push((texture, view.unwrap()));
            }
            Ok(Self { video, context, list, processor, source, out, next: 0 })
        }
    }

    pub fn source(&self) -> (u32, u32) {
        self.source
    }

    /// `picture` may be larger than the part that counts.
    pub fn run(&mut self, picture: &ID3D11Texture2D) -> Result<ID3D11Texture2D> {
        unsafe {
            let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC { ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D, ..Default::default() };
            let mut view = None;
            self.video.CreateVideoProcessorInputView(picture, &self.list, &desc, Some(&mut view))?;
            let all = RECT { left: 0, top: 0, right: self.source.0 as i32, bottom: self.source.1 as i32 };
            self.context.VideoProcessorSetStreamSourceRect(&self.processor, 0, true, Some(&all));
            let (texture, out) = &self.out[self.next];
            let mut stream = [D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: std::mem::ManuallyDrop::new(view),
                ..Default::default()
            }];
            let done = self.context.VideoProcessorBlt(&self.processor, out, 0, &stream);
            std::mem::ManuallyDrop::drop(&mut stream[0].pInputSurface);
            done?;
            self.next = (self.next + 1) % self.out.len();
            Ok(texture.clone())
        }
    }
}
