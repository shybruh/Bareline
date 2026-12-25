//! Windows only warns programs with a window that it is shutting down.

use std::sync::OnceLock;
use std::thread;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::SetProcessShutdownParameters;
use windows::Win32::UI::WindowsAndMessaging::*;

static ACTION: OnceLock<fn()> = OnceLock::new();

/// Calls `action` when the user signs out, restarts or shuts down.
pub fn on_shutdown(action: fn()) {
    if ACTION.set(action).is_err() {
        return;
    }
    thread::spawn(|| unsafe {
        super::init_thread();
        // Be told before other apps are closed.
        let _ = SetProcessShutdownParameters(0x3FF, 0);
        let Ok(module) = GetModuleHandleW(None) else { return };
        let class = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: module.into(), lpszClassName: w!("BarelineShutdown"), ..Default::default() };
        RegisterClassW(&class);
        let style = WINDOW_EX_STYLE(0);
        if CreateWindowExW(style, class.lpszClassName, w!(""), WINDOW_STYLE(0), 0, 0, 0, 0, None, None, Some(class.hInstance), None).is_err() {
            return;
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            DispatchMessageW(&msg);
        }
    });
}

unsafe extern "system" fn proc(window: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_ENDSESSION && w.0 != 0 {
        if let Some(action) = ACTION.get() {
            action();
        }
    }
    DefWindowProcW(window, msg, w, l)
}
