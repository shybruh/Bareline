//! The window around a plugin's own controls.

use std::cell::RefCell;
use std::sync::Once;
use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::{GetStockObject, BLACK_BRUSH, HBRUSH};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::{BOOL, HSTRING};

#[derive(Clone, Copy)]
pub enum Event {
    Close,
    Size(i32, i32),
}

thread_local! {
    /// Handled by the main loop, never in the middle of a plugin's own code.
    static EVENTS: RefCell<Vec<(isize, Event)>> = const { RefCell::new(Vec::new()) };
}

pub fn take_events() -> Vec<(isize, Event)> {
    EVENTS.with_borrow_mut(std::mem::take)
}

pub struct Window(pub HWND);

impl Window {
    pub fn new(title: &str) -> Option<Self> {
        static ONCE: Once = Once::new();
        unsafe {
            let module: HINSTANCE = GetModuleHandleW(None).ok()?.into();
            ONCE.call_once(|| {
                RegisterClassW(&WNDCLASSW {
                    lpfnWndProc: Some(proc),
                    hInstance: module,
                    hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                    // The app's own icon, if it has one.
                    hIcon: LoadIconW(Some(module), windows_core::PCWSTR(32512 as *const u16)).unwrap_or_default(),
                    hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
                    lpszClassName: w!("BarelinePlugin"),
                    ..Default::default()
                });
            });
            let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
            let at = CW_USEDEFAULT;
            let name = HSTRING::from(title);
            let window =
                CreateWindowExW(WINDOW_EX_STYLE(0), w!("BarelinePlugin"), &name, style, at, at, 600, 400, None, None, Some(module), None).ok()?;
            let dark = BOOL::from(true);
            let _ = DwmSetWindowAttribute(window, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as _, size_of::<BOOL>() as u32);
            Some(Self(window))
        }
    }

    pub fn id(&self) -> isize {
        self.0 .0 as isize
    }

    pub fn show(&self, resizable: bool) {
        unsafe {
            if resizable {
                let style = GetWindowLongPtrW(self.0, GWL_STYLE) | (WS_THICKFRAME | WS_MAXIMIZEBOX).0 as isize;
                SetWindowLongPtrW(self.0, GWL_STYLE, style);
            }
            let _ = ShowWindow(self.0, SW_RESTORE);
            let _ = SetForegroundWindow(self.0);
        }
    }
}

/// Makes the space inside the frame `w` by `h`.
pub fn fit(window: HWND, w: i32, h: i32) {
    unsafe {
        let mut now = RECT::default();
        if GetClientRect(window, &mut now).is_ok() && (now.right, now.bottom) == (w, h) {
            return;
        }
        let style = WINDOW_STYLE(GetWindowLongPtrW(window, GWL_STYLE) as u32);
        let mut r = RECT { left: 0, top: 0, right: w, bottom: h };
        let _ = AdjustWindowRectExForDpi(&mut r, style, false, WINDOW_EX_STYLE(0), GetDpiForWindow(window));
        let flags = SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE;
        let _ = SetWindowPos(window, None, 0, 0, r.right - r.left, r.bottom - r.top, flags);
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

unsafe extern "system" fn proc(window: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let event = match msg {
        WM_CLOSE => Event::Close,
        WM_SIZE if w.0 as u32 != SIZE_MINIMIZED => Event::Size((l.0 & 0xFFFF) as i32, (l.0 >> 16 & 0xFFFF) as i32),
        _ => return DefWindowProcW(window, msg, w, l),
    };
    EVENTS.with_borrow_mut(|all| all.push((window.0 as isize, event)));
    LRESULT(0)
}
