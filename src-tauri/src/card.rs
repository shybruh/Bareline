//! Small cards in the corner of the screen. One says that a game is being
//! recorded, and lets clicks through. The other says what was saved once the
//! game is closed, and can be pressed. Neither takes the focus. Clips show only
//! the game's window, so they aren't in them.

use crate::mark;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::thread;
use std::time::{Duration, Instant};
use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::SystemServices::SS_NOTIFY;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const STAY: f32 = 4.0;
/// For one that can be pressed. It also waits while the mouse is on it.
const WAIT: f32 = 12.0;
/// How long it stays at least once the mouse has left.
const AFTER: f32 = 3.0;
const FADE: f32 = 0.2;

const BACK: [u8; 3] = [0x14, 0x1a, 0x1d];
const LIT: [u8; 3] = [0x1d, 0x25, 0x29];
const EDGE: [u8; 3] = [0x2c, 0x34, 0x38];
const GREY: [u8; 3] = [0xa3, 0xad, 0xb3];

/// Counts up, so that an older card can tell that there is a new one.
static LATEST: AtomicU32 = AtomicU32::new(0);

type Press = Box<dyn FnOnce() + Send>;

struct Card {
    title: String,
    about: String,
    /// For a recording to disk.
    dot: bool,
    press: Option<Press>,
}

/// What the mouse is on.
#[derive(Clone, Copy, PartialEq)]
enum Mouse {
    Away,
    Card,
    Close,
}

/// On the screen where this window is. `dot` is for a recording to disk.
pub fn show(over: isize, title: String, about: String, dot: bool) {
    start(over, Card { title, about, dot, press: None })
}

/// On the screen the user is looking at. `press` is called for a click, unless
/// it closes the card.
pub fn ask(title: String, about: String, press: impl FnOnce() + Send + 'static) {
    let front = unsafe { GetForegroundWindow() };
    start(front.0 as isize, Card { title, about, dot: false, press: Some(Box::new(press)) })
}

fn start(over: isize, card: Card) {
    let mine = LATEST.fetch_add(1, Relaxed) + 1;
    thread::spawn(move || {
        if let Err(e) = unsafe { run(mine, HWND(over as _), card) } {
            eprintln!("could not show a card: {e}");
        }
    });
}

unsafe fn run(mine: u32, over: HWND, card: Card) -> windows::core::Result<()> {
    SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    let screen = MonitorFromWindow(over, MONITOR_DEFAULTTOPRIMARY);
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    GetMonitorInfoW(screen, &mut info).ok()?;
    let (mut dpi, mut same) = (96, 96);
    let _ = GetDpiForMonitor(screen, MDT_EFFECTIVE_DPI, &mut dpi, &mut same);
    let scale = dpi as f32 / 96.0;
    let mut picture = Picture::draw(&card, Mouse::Away, scale)?;
    let asks = card.press.is_some();

    let through = if asks { WINDOW_EX_STYLE(0) } else { WS_EX_TRANSPARENT };
    let how = through | WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
    // Without the second style, clicks go to what is below.
    let style = WS_POPUP | WINDOW_STYLE(SS_NOTIFY.0);
    let window = CreateWindowExW(how, w!("Static"), w!("Bareline"), style, 0, 0, 0, 0, None, None, None, None)?;
    let gap = (20.0 * scale) as i32;
    let at = POINT { x: info.rcMonitor.right - gap - picture.size.cx, y: info.rcMonitor.top + gap };
    let (started, mut before) = (Instant::now(), Instant::now());
    let mut left = if asks { WAIT } else { STAY };
    let mut last = None;
    let mut down = false;
    let mut pressed = None;
    let result = loop {
        let mut m = MSG::default();
        while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
            match m.message {
                WM_LBUTTONDOWN => down = true,
                WM_LBUTTONUP if down => pressed = Some(picture.on(m.lParam.0 as i16 as i32)),
                WM_MOUSEMOVE => drop(LoadCursorW(None, IDC_HAND).map(|c| SetCursor(Some(c)))),
                _ => {}
            }
            DispatchMessageW(&m);
        }
        if pressed.is_some() {
            break Ok(());
        }
        let mut mouse = Mouse::Away;
        let mut p = POINT::default();
        if asks && GetCursorPos(&mut p).is_ok() {
            let (x, y) = (p.x - at.x, p.y - at.y);
            if (0..picture.size.cx).contains(&x) && (0..picture.size.cy).contains(&y) {
                mouse = picture.on(x);
            }
        }
        if mouse == Mouse::Away {
            left -= before.elapsed().as_secs_f32();
        } else {
            left = left.max(AFTER);
        }
        before = Instant::now();
        if left <= 0.0 || LATEST.load(Relaxed) != mine {
            break Ok(());
        }
        let alpha = ((started.elapsed().as_secs_f32() / FADE).min(left / FADE).clamp(0.0, 1.0) * 255.0) as u8;
        if last != Some((alpha, mouse)) {
            if last.is_some_and(|(_, m)| m != mouse) {
                match Picture::draw(&card, mouse, scale) {
                    Ok(p) => picture = p,
                    Err(e) => break Err(e),
                }
            }
            let blend = BLENDFUNCTION { SourceConstantAlpha: alpha, AlphaFormat: AC_SRC_ALPHA as u8, ..Default::default() };
            let (from, size) = (POINT::default(), picture.size);
            if let Err(e) = UpdateLayeredWindow(
                window,
                None,
                Some(&at),
                Some(&size),
                Some(picture.dc),
                Some(&from),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            ) {
                break Err(e);
            }
            if last.is_none() {
                let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
            }
            last = Some((alpha, mouse));
        }
        thread::sleep(Duration::from_millis(if alpha == 255 { 50 } else { 12 }));
    };
    let _ = DestroyWindow(window);
    if let (Some(Mouse::Card), Some(press)) = (pressed, card.press) {
        press();
    }
    result
}

/// The finished card, the way Windows wants it: BGRA, with the colours already
/// multiplied by how much they cover.
struct Picture {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    size: SIZE,
    bits: *mut u8,
    /// Where the part that closes it begins.
    close: i32,
}

impl Drop for Picture {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

impl Picture {
    unsafe fn new(wide: i32, high: i32) -> windows::core::Result<Self> {
        let about = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: wide,
                // Negative means that the top row comes first.
                biHeight: -high,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let bitmap = CreateDIBSection(None, &about, DIB_RGB_COLORS, &mut bits, None, 0)?;
        let dc = CreateCompatibleDC(None);
        let old = SelectObject(dc, bitmap.into());
        Ok(Self { dc, bitmap, old, size: SIZE { cx: wide, cy: high }, bits: bits as _, close: wide })
    }

    fn pixels(&mut self) -> &mut [[u8; 4]] {
        unsafe {
            // Windows may still be drawing.
            let _ = GdiFlush();
            std::slice::from_raw_parts_mut(self.bits as _, (self.size.cx * self.size.cy) as usize)
        }
    }

    fn on(&self, x: i32) -> Mouse {
        if x < self.close {
            Mouse::Card
        } else {
            Mouse::Close
        }
    }

    unsafe fn draw(card: &Card, mouse: Mouse, scale: f32) -> windows::core::Result<Self> {
        let px = |v: f32| (v * scale).round() as i32;
        let lines = [Line::new(&card.title, px(14.0), 600), Line::new(&card.about, px(12.0), 400)];
        let most = px(280.0);
        let probe = Self::new(1, 1)?;
        let long = lines.iter().map(|l| l.width(probe.dc)).max().unwrap_or_default().min(most);
        let (mark, left, high) = (px(24.0), px(54.0), px(58.0));
        let close = left + long + px(18.0);
        let mut all = Self::new(close + if card.press.is_some() { px(38.0) } else { 0 }, high)?;
        all.close = close;
        let wide = all.size.cx;

        SetBkMode(all.dc, TRANSPARENT);
        SetTextColor(all.dc, COLORREF(0xffffff));
        let (first, second) = (px(19.0), px(17.0));
        let top = (high - first - second) / 2;
        lines[0].draw(all.dc, RECT { left, top, right: left + long, bottom: top + first });
        lines[1].draw(all.dc, RECT { left, top: top + first, right: left + long, bottom: high });

        // So far it is white on black, which says how much the text covers.
        let logo = mark::draw(mark as u32, mark::LIGHT, card.dot);
        let (x0, y0) = (px(16.0), (high - mark) / 2);
        let (hw, hh, r) = (wide as f32 / 2.0, high as f32 / 2.0, 10.0 * scale);
        let back = if mouse == Mouse::Away { BACK } else { LIT };
        // The middle of the cross.
        let (cx, cy) = (close as f32 + 14.0 * scale, hh);
        let cross = if mouse == Mouse::Close { mark::LIGHT } else { GREY };
        for (i, p) in all.pixels().iter_mut().enumerate() {
            let (x, y) = (i as i32 % wide, i as i32 / wide);
            let text = p[1] as f32 / 255.0;
            // How far inside the rounded edge this is.
            let (dx, dy) = ((x as f32 + 0.5 - hw).abs() - hw + r, (y as f32 + 0.5 - hh).abs() - hh + r);
            let deep = r - dx.max(0.0).hypot(dy.max(0.0)) - dx.max(dy).min(0.0);
            let mut c = mix(EDGE, back, (deep - scale.round() + 0.5).clamp(0.0, 1.0));
            c = mix(c, if y < top + first { mark::LIGHT } else { GREY }, text);
            if (0..mark).contains(&(x - x0)) && (0..mark).contains(&(y - y0)) {
                let l = &logo[((y - y0) * mark + x - x0) as usize * 4..][..4];
                c = mix(c, [l[0], l[1], l[2]], l[3] as f32 / 255.0);
            }
            if card.press.is_some() {
                let (dx, dy) = ((x as f32 + 0.5 - cx).abs(), (y as f32 + 0.5 - cy).abs());
                // To the nearest point of the diagonal.
                let along = ((dx + dy) / 2.0).min(4.5 * scale);
                let far = (dx - along).hypot(dy - along);
                c = mix(c, cross, (0.75 * scale - far + 0.5).clamp(0.0, 1.0));
            }
            let cover = (deep + 0.5).clamp(0.0, 1.0) * 0.96;
            let of = |v: u8| (v as f32 * cover).round() as u8;
            *p = [of(c[2]), of(c[1]), of(c[0]), (cover * 255.0).round() as u8];
        }
        Ok(all)
    }
}

fn mix(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    std::array::from_fn(|i| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t).round() as u8)
}

struct Line {
    text: Vec<u16>,
    font: HFONT,
}

impl Line {
    unsafe fn new(text: &str, high: i32, weight: i32) -> Self {
        // Coloured edges would need to know what is behind the card.
        let quality = ANTIALIASED_QUALITY;
        let face = if weight > 400 { w!("Segoe UI Semibold") } else { w!("Segoe UI") };
        let font = CreateFontW(-high, 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, quality, 0, face);
        Self { text: text.encode_utf16().collect(), font }
    }

    unsafe fn put(&self, dc: HDC, place: &mut RECT, how: DRAW_TEXT_FORMAT) {
        let old = SelectObject(dc, self.font.into());
        // It may write past the end to add dots.
        let mut text = self.text.clone();
        text.reserve(4);
        DrawTextW(dc, &mut text, place, how | DT_SINGLELINE | DT_NOPREFIX);
        SelectObject(dc, old);
    }

    unsafe fn width(&self, dc: HDC) -> i32 {
        let mut place = RECT::default();
        self.put(dc, &mut place, DT_CALCRECT);
        place.right
    }

    unsafe fn draw(&self, dc: HDC, mut place: RECT) {
        self.put(dc, &mut place, DT_END_ELLIPSIS);
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        let _ = unsafe { DeleteObject(self.font.into()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ABOUT: &str = "Replay on · Alt+F10 to clip";

    fn card(title: &str, about: &str, dot: bool, asks: bool) -> Card {
        Card { title: title.into(), about: about.into(), dot, press: asks.then(|| Box::new(|| {}) as Press) }
    }

    #[test]
    fn fits_its_text_and_has_round_corners() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let wide = |title: &str| {
                let mut p = unsafe { Picture::draw(&card(title, ABOUT, false, false), Mouse::Away, scale).unwrap() };
                let cx = p.size.cx;
                let all = p.pixels();
                assert_eq!(all[0], [0; 4]);
                assert!(all[all.len() / 2][3] > 240);
                // Windows takes nothing brighter than how much it covers.
                assert!(all.iter().all(|p| p[..3].iter().all(|c| *c <= p[3])));
                cx
            };
            let short = wide("Valorant");
            assert!(wide("A game with quite a long name") > short);
            assert!(wide(&"Very long ".repeat(40)) <= (353.0 * scale) as i32);
        }
    }

    #[test]
    #[ignore = "writes pictures to look at"]
    fn pictures() {
        for (i, (card, mouse, scale)) in [
            (card("Counter-Strike 2", ABOUT, false, false), Mouse::Away, 1.0),
            (card("3 clips captured", "Valorant", false, true), Mouse::Away, 1.0),
            (card("3 clips captured", "Valorant", false, true), Mouse::Close, 1.0),
            (card("1 clip captured", "Counter-Strike 2", false, true), Mouse::Card, 1.5),
        ]
        .into_iter()
        .enumerate()
        {
            let mut p = unsafe { Picture::draw(&card, mouse, scale).unwrap() };
            let (w, h) = (p.size.cx, p.size.cy);
            std::fs::write(format!("target/card-{i}-{w}x{h}.bgra"), p.pixels().as_flattened()).unwrap();
        }
    }

    #[test]
    #[ignore = "shows on the screen"]
    fn on_the_screen() {
        unsafe {
            let front = GetForegroundWindow();
            show(front.0 as isize, "Counter-Strike 2".into(), ABOUT.into(), false);
            thread::sleep(Duration::from_secs(1));
            let card = FindWindowW(w!("Static"), w!("Bareline")).expect("no card");
            assert!(IsWindowVisible(card).as_bool());
            let mut r = RECT::default();
            GetWindowRect(card, &mut r).unwrap();
            println!("{r:?}");
            assert_eq!(front, GetForegroundWindow(), "took the focus");
            assert_ne!(card, WindowFromPoint(POINT { x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2 }), "takes clicks");
            // A newer one takes its place.
            show(front.0 as isize, "Valorant".into(), "Recording".into(), true);
            thread::sleep(Duration::from_secs(5));
            assert!(FindWindowW(w!("Static"), w!("Bareline")).is_err(), "still there");
        }
    }

    #[test]
    #[ignore = "shows on the screen"]
    fn can_be_pressed_and_closed() {
        static PRESSED: AtomicU32 = AtomicU32::new(0);
        let find = || unsafe { FindWindowW(w!("Static"), w!("Bareline")) };
        for closes in [false, true] {
            ask("3 clips captured".into(), "Valorant".into(), || {
                PRESSED.fetch_add(1, Relaxed);
            });
            thread::sleep(Duration::from_millis(700));
            let card = find().expect("no card");
            unsafe {
                let mut r = RECT::default();
                GetWindowRect(card, &mut r).unwrap();
                let (wide, high) = (r.right - r.left, r.bottom - r.top);
                assert_eq!(card, WindowFromPoint(POINT { x: r.left + wide / 2, y: r.top + high / 2 }), "lets clicks through");
                assert_ne!(card, GetForegroundWindow(), "took the focus");
                let x = if closes { wide - 10 } else { wide / 3 };
                for message in [WM_LBUTTONDOWN, WM_LBUTTONUP] {
                    PostMessageW(Some(card), message, WPARAM(0), LPARAM((high / 2 << 16 | x) as _)).unwrap();
                }
            }
            thread::sleep(Duration::from_millis(300));
            assert!(find().is_err(), "still there");
            assert_eq!(PRESSED.load(Relaxed), 1);
        }
    }
}
