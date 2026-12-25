//! Records a window of its own that flashes once a second, with a beep handed
//! over at the same moment (nothing is played), and saves it.
//! record look <width> <height> [crop]
//! record watch <window|own> <seconds> <file> [minimize|<width>x<height>]
//! record export <from> <to> <game,chat,media,mic> <start-end> ...
//! record <h264|hevc> <seconds> <file> [resize]
//! With RATE=<Mbps>, that rate and a window full of noise.

use bareline_audio::tap;
use bareline_capture::encoder::Codec;
use bareline_capture::replay::{Options, Rate, Recorder};
use bareline_capture::screen::Target;
use bareline_capture::{now, SECOND};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering::*};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::w;

static WINDOW: AtomicIsize = AtomicIsize::new(0);
static STOP: AtomicBool = AtomicBool::new(false);

/// White and beeping for the first tenth of every second.
fn on(at: i64) -> bool {
    at.rem_euclid(SECOND) < SECOND / 10
}

fn cpu() -> f64 {
    let mut t = [FILETIME::default(); 4];
    let [a, b, c, d] = &mut t;
    unsafe { GetProcessTimes(GetCurrentProcess(), a, b, c, d).unwrap() };
    [t[2], t[3]].iter().map(|f| ((f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64) as f64 / 1e7).sum()
}

fn window() {
    unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        unsafe { DefWindowProcW(h, m, w, l) }
    }
    unsafe {
        let class = WNDCLASSW { lpfnWndProc: Some(proc), lpszClassName: w!("bareline-check"), ..Default::default() };
        RegisterClassW(&class);
        // Behind everything, and never takes the keyboard.
        let ex = WINDOW_EX_STYLE::default();
        let h =
            CreateWindowExW(ex, w!("bareline-check"), w!("Bareline check"), WS_POPUP, 40, 40, 1280, 720, None, None, None, None).unwrap();
        let _ = SetWindowPos(h, Some(HWND_BOTTOM), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
        WINDOW.store(h.0 as isize, SeqCst);
        let dc = GetDC(Some(h));
        let mut step = 0;
        let mut noise: Vec<u32> = std::env::var("RATE").map_or(vec![], |_| vec![0; 1280 * 1080]);
        let mut seed = 1u32;
        for n in &mut noise {
            (seed ^= seed << 13, seed ^= seed >> 17, seed ^= seed << 5);
            *n = seed & 0x7f7f7f;
        }
        while !STOP.load(Relaxed) {
            let mut m = MSG::default();
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&m);
            }
            let mut r = RECT::default();
            let _ = GetClientRect(h, &mut r);
            let white = on(now());
            FillRect(dc, &r, HBRUSH(GetStockObject(if white { WHITE_BRUSH } else { BLACK_BRUSH }).0));
            if !noise.is_empty() {
                let mut info = BITMAPINFO::default();
                info.bmiHeader = BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: 1280,
                    biHeight: 720,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                };
                let from = noise[(step as usize * 7919) % (1280 * 360)..].as_ptr();
                StretchDIBits(dc, 0, 0, 1280, 720, 0, 0, 1280, 720, Some(from as _), &info, DIB_RGB_COLORS, SRCCOPY);
            }
            // Something that always moves, so there is always a new picture.
            step = (step + 7) % 1200;
            FillRect(dc, &RECT { left: step, top: 700, right: step + 60, bottom: 712 }, HBRUSH(GetStockObject(GRAY_BRUSH).0));
            std::thread::sleep(Duration::from_millis(4));
        }
        ReleaseDC(Some(h), dc);
        let _ = DestroyWindow(h);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args[0] == "look" {
        // Pixels of a game's kills from ffmpeg, four pictures a second.
        use bareline_capture::watch::{Counter, Game};
        use std::io::Read;
        let game = if args[1] == "valorant" { Game::Valorant } else { Game::Overwatch };
        let size = (args[2].parse().unwrap(), args[3].parse().unwrap());
        let (x, y, w, h) = game.part(size);
        if args.len() > 4 {
            return println!("crop={w}:{h}:{x}:{y}");
        }
        let mut from = std::io::stdin().lock();
        let mut pixels = vec![0; (w * h * 4) as usize];
        let (mut counter, mut n, mut all, mut busy) = (Counter::default(), 0, 0, Duration::ZERO);
        while from.read_exact(&mut pixels).is_ok() {
            let start = Instant::now();
            let new = counter.feed((game, pixels.clone(), (w, h), n * SECOND / 4));
            busy += start.elapsed();
            for at in new {
                all += 1;
                print!("{:.2} ", at as f64 / SECOND as f64);
            }
            n += 1;
        }
        return println!("\n{w}x{h}: {all} kills in {n} pictures, {:.2} ms each", busy.as_secs_f64() * 1000.0 / n as f64);
    }
    if args[0] == "aac" {
        // Where a click at sample 48000 ends up in the packets.
        bareline_audio::win::init_thread();
        let mut e = bareline_capture::aac::Aac::new(bareline_capture::aac::BITRATE).unwrap();
        let mut out = Vec::new();
        for i in 0..100 {
            let mut pcm = [[0i16; 2]; 1024];
            if i == 48_000 / 1024 {
                pcm[48_000 % 1024] = [30_000; 2];
            }
            e.put(&pcm, |d| {
                let n = d.len() + 7;
                out.extend([0xff, 0xf1, 0x4c, 0x80 | (n >> 11) as u8, (n >> 3) as u8, (n << 5) as u8 | 0x1f, 0xfc]);
                out.extend(d);
            })
            .unwrap();
        }
        return std::fs::write(&args[1], out).unwrap();
    }
    if args[0] == "sound" {
        // One track the way the app's window gets it.
        let mut m = bareline_capture::reader::Movie::open(args[1].as_ref()).unwrap();
        let i = m.sound.iter().position(|t| t.name == args[2]).unwrap();
        let time = |i: usize, or| args.get(i).map_or(or, |v| v.parse().unwrap());
        let (skip, sound) = m.aac(i, time(4, 0.0), time(5, 1e6)).unwrap();
        let mut out = skip.to_le_bytes().to_vec();
        out.extend(sound);
        return std::fs::write(&args[3], out).unwrap();
    }
    if args[0] == "load" {
        // load <seconds> <copies>: keeps the graphics card busy, like a game.
        use windows::Win32::Graphics::Direct3D11::*;
        use windows::Win32::Graphics::Dxgi::Common::*;
        let gpu = bareline_capture::gpu::Gpu::new(false).unwrap();
        let desc = D3D11_TEXTURE2D_DESC {
            Width: 4096,
            Height: 4096,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            ..Default::default()
        };
        let [a, b] = [0, 1].map(|_| unsafe {
            let mut t = None;
            gpu.device.CreateTexture2D(&desc, None, Some(&mut t)).unwrap();
            t.unwrap()
        });
        let query = |_| unsafe {
            let mut q = None;
            gpu.device.CreateQuery(&D3D11_QUERY_DESC { Query: D3D11_QUERY_EVENT, MiscFlags: 0 }, Some(&mut q)).unwrap();
            q.unwrap()
        };
        let done: Vec<ID3D11Query> = (0..3).map(query).collect();
        let (t, mut n) = (Instant::now(), 0);
        while t.elapsed().as_secs_f64() < args[1].parse().unwrap() {
            unsafe {
                for _ in 0..args[2].parse().unwrap() {
                    gpu.context.CopyResource(&a, &b);
                }
                gpu.context.End(&done[n % 3]);
                gpu.context.Flush();
                n += 1;
                // Two frames ahead, as games are.
                let mut ok = 0i32;
                while n >= 3 && ok == 0 {
                    let _ = gpu.context.GetData(&done[n % 3], Some(&mut ok as *mut _ as _), 4, 0);
                    std::thread::sleep(Duration::from_micros(300));
                }
            }
        }
        return println!("{:.0} frames a second", n as f64 / t.elapsed().as_secs_f64());
    }
    if args[0] == "export" {
        // export <from> <to> <game,chat,media,mic> <start-end> ...
        bareline_audio::win::init_thread();
        let pair = |s: &String| s.split_once('-').map(|(a, b)| (a.parse().unwrap(), b.parse().unwrap())).unwrap();
        let limit = std::env::var("LIMIT").ok().map(|v| v.parse().unwrap());
        let parts: Vec<(f64, f64)> = args[4..].iter().map(pair).collect();
        let volumes: Vec<f32> = args[3].split(',').map(|v| v.parse().unwrap()).collect();
        let t = Instant::now();
        let mut last = 0.0;
        bareline_capture::export::export(args[1].as_ref(), args[2].as_ref(), &parts, volumes.try_into().unwrap(), limit, |p| {
            assert!((0.0..=1.0).contains(&p));
            last = p;
        })
        .unwrap();
        println!("kills {:?}", bareline_capture::reader::Movie::open(args[2].as_ref()).unwrap().kills);
        return println!("exported in {:?}, progress reached {last:.2}", t.elapsed());
    }
    if args[0] == "cycle" {
        let win = std::thread::spawn(window);
        while WINDOW.load(SeqCst) == 0 {
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut listen = tap::tap().1;
        for i in 0..args[1].parse().unwrap() {
            let codec = if i % 2 == 0 { Codec::H264 } else { Codec::Hevc };
            let rec =
                Recorder::start(Target::Window(WINDOW.load(SeqCst)), Options { codec, height: None, fps: 60, rate: Rate::Times(1.0), seconds: 5 }, listen, |_| {});
            std::thread::sleep(Duration::from_millis(250 + i * 37 % 200));
            let r = rec.report();
            println!("{i} {codec:?} {:.2} s {:?}", r.seconds, r.error);
            listen = rec.stop().unwrap();
        }
        STOP.store(true, SeqCst);
        return win.join().unwrap();
    }
    if args[0] == "recover" {
        return println!("{:?}", bareline_capture::tape::recover(args[1].as_ref()));
    }
    if args[0] == "watch" {
        // Records another program's window, silent, and says what goes wrong.
        // Or our own, which changes 3 s in and goes back 3 s later.
        let own = args[1] == "own";
        let win = own.then(|| std::thread::spawn(window));
        while own && WINDOW.load(SeqCst) == 0 {
            std::thread::sleep(Duration::from_millis(5));
        }
        let target = if own { WINDOW.load(SeqCst) } else { args[1].parse().unwrap() };
        let (mut tap, listen) = tap::tap();
        let options = Options { codec: Codec::H264, height: None, fps: 60, rate: Rate::Times(1.0), seconds: 60 };
        let mut rec = Recorder::start(Target::Window(target), options, listen, |_| {});
        let file = std::path::PathBuf::from(&args[3]);
        let mut n = 0;
        let start = Instant::now();
        rec.begin(bareline_capture::tape::Desk {
            path: Box::new(move || {
                n += 1;
                Ok(file.with_extension(format!("{n}.mp4")))
            }),
            kills: Box::new(Vec::new),
            done: Box::new(move |r| println!("{:.1} s: {r:?}", start.elapsed().as_secs_f64())),
        });
        let change = |back: bool| unsafe {
            let h = HWND(target as _);
            match args.get(4).map(|a| a.split_once('x')) {
                Some(Some((w, h2))) => {
                    let (w, h2) = if back { (1280, 720) } else { (w.parse().unwrap(), h2.parse().unwrap()) };
                    let _ = SetWindowPos(h, Some(HWND_BOTTOM), 0, 0, w, h2, SWP_NOMOVE | SWP_NOACTIVATE);
                }
                Some(None) => drop(ShowWindow(h, if back { SW_SHOWNOACTIVATE } else { SW_SHOWMINNOACTIVE })),
                None => {}
            }
        };
        let (mut last, mut step) = (String::new(), 0);
        let mut at = now() - 250_000;
        while start.elapsed().as_secs() < args[2].parse().unwrap() {
            if own && step < 2 && start.elapsed().as_secs() >= 3 * (step + 1) {
                change(step == 1);
                step += 1;
                println!("{:.1} s: {}", start.elapsed().as_secs_f64(), if step == 1 { "changed" } else { "back" });
            }
            while at + 250_000 <= now() {
                if tap.on() {
                    tap.put(&[[[0.0; 2]; 4]; 480]);
                }
                at += SECOND / 100;
            }
            std::thread::sleep(Duration::from_millis(5));
            let r = rec.report();
            let state = format!("alive {} {:?} {:?} busy {}", rec.alive(), r.format.map(|f| f.size), r.error, r.busy);
            if state != last {
                println!("{:.1} s: {state}", start.elapsed().as_secs_f64());
                last = state;
            }
        }
        println!("late {}", rec.report().late);
        rec.stop();
        STOP.store(true, SeqCst);
        return win.into_iter().for_each(|w| w.join().unwrap());
    }
    if args[0] == "tape" {
        // tape <seconds> <file> [resize]: straight to disk.
        let win = std::thread::spawn(window);
        while WINDOW.load(SeqCst) == 0 {
            std::thread::sleep(Duration::from_millis(5));
        }
        let (mut tap, listen) = tap::tap();
        let options = Options { codec: Codec::H264, height: Some(1080), fps: 60, rate: Rate::Times(1.0), seconds: 5 };
        let mut rec = Recorder::start(Target::Window(WINDOW.load(SeqCst)), options, listen, |_| {});
        let sound = std::thread::spawn(move || {
            let mut at = now() - 250_000;
            while !STOP.load(Relaxed) {
                if at + 250_000 > now() {
                    std::thread::sleep(Duration::from_millis(2));
                    continue;
                }
                let sample = |i: i64| {
                    let t = at + i * SECOND / 48_000;
                    let v = if on(t) { (t as f64 / SECOND as f64 * 1000.0 * std::f64::consts::TAU).sin() as f32 * 0.25 } else { 0.0 };
                    [[v; 2], [0.0; 2], [v / 2.0; 2], [0.0; 2]]
                };
                let block: Vec<_> = (0..480).map(sample).collect();
                if tap.on() {
                    tap.put(&block);
                }
                at += SECOND / 100;
            }
        });
        std::thread::sleep(Duration::from_secs(2));
        let (file, mut n) = (std::path::PathBuf::from(&args[2]), 0);
        rec.begin(bareline_capture::tape::Desk {
            path: Box::new(move || {
                n += 1;
                Ok(if n == 1 { file.clone() } else { file.with_file_name(format!("{n} {}", file.file_name().unwrap().to_string_lossy())) })
            }),
            kills: Box::new(|| (0..now() / SECOND).rev().take(3).map(|s| s * SECOND).collect()),
            done: Box::new(|r| println!("{r:?}")),
        });
        let seconds: u64 = args[1].parse().unwrap();
        let c = (Instant::now(), cpu());
        std::thread::sleep(Duration::from_secs(seconds / 2));
        if args.get(3).is_some() {
            let h = HWND(WINDOW.load(SeqCst) as _);
            unsafe { SetWindowPos(h, Some(HWND_BOTTOM), 0, 0, 1000, 720, SWP_NOMOVE | SWP_NOACTIVATE).unwrap() };
        }
        std::thread::sleep(Duration::from_secs(seconds - seconds / 2));
        println!("cpu {:.2}% of one core", 100.0 * (cpu() - c.1) / c.0.elapsed().as_secs_f64());
        let t = Instant::now();
        rec.end().unwrap().join().unwrap();
        println!("finished in {:?}, {:?}", t.elapsed(), rec.report());
        rec.stop();
        STOP.store(true, SeqCst);
        win.join().unwrap();
        return sound.join().unwrap();
    }
    let rate = std::env::var("RATE").map_or(Rate::Times(1.0), |r| Rate::Fixed(r.parse::<u32>().unwrap() * 1_000_000));
    let codec = if args[0] == "hevc" { Codec::Hevc } else { Codec::H264 };
    let seconds: u32 = args[1].parse().unwrap();
    let win = std::thread::spawn(window);
    while WINDOW.load(SeqCst) == 0 {
        std::thread::sleep(Duration::from_millis(5));
    }
    let (mut tap, listen) = tap::tap();
    let options = Options { codec, height: Some(1080), fps: 60, rate, seconds };
    let rec = Recorder::start(Target::Window(WINDOW.load(SeqCst)), options, listen, |_| {});
    rec.look(Some(bareline_capture::watch::Game::Valorant));

    // Stands in for the mixer: 10 ms blocks, handed over 25 ms late.
    let sound = std::thread::spawn(move || {
        let mut at = now() - 250_000;
        while !STOP.load(Relaxed) {
            if at + 250_000 > now() {
                std::thread::sleep(Duration::from_millis(2));
                continue;
            }
            let block: Vec<_> = (0..480i64)
                .map(|i| {
                    let t = at + i * SECOND / 48_000;
                    let v = if on(t) { (t as f64 / SECOND as f64 * 1000.0 * std::f64::consts::TAU).sin() as f32 * 0.25 } else { 0.0 };
                    // Game beeps, chat is silent, media half as loud, mic silent.
                    [[v; 2], [0.0; 2], [v / 2.0; 2], [0.0; 2]]
                })
                .collect();
            if tap.on() {
                tap.put(&block);
            }
            at += SECOND / 100;
        }
    });
    std::thread::sleep(Duration::from_secs(2));
    let (t, c) = (Instant::now(), cpu());
    if args.get(3).is_some() {
        std::thread::sleep(Duration::from_secs(2));
        let h = HWND(WINDOW.load(SeqCst) as _);
        unsafe { SetWindowPos(h, Some(HWND_BOTTOM), 0, 0, 1000, 720, SWP_NOMOVE | SWP_NOACTIVATE).unwrap() };
    }
    std::thread::sleep(Duration::from_secs(seconds as u64 + 3));
    println!("cpu {:.2}% of one core, including drawing the test window", 100.0 * (cpu() - c) / t.elapsed().as_secs_f64());
    println!("{:?}", rec.report());
    let took = Instant::now();
    let mut clip = rec.snapshot(seconds).expect("a clip");
    // A kill at every flash.
    let second = now() / SECOND;
    clip.mark(&(second - 60..=second).map(|s| s * SECOND).collect::<Vec<_>>());
    println!("clip of {:.2} s, ready after {:?}", clip.seconds(), took.elapsed());
    clip.save(args[2].as_ref()).unwrap();
    println!("saved after {:?}, {} KB", took.elapsed(), std::fs::metadata(&args[2]).unwrap().len() / 1024);
    println!("still running: {}, sound came back: {}", rec.alive(), rec.stop().is_some());
    STOP.store(true, SeqCst);
    win.join().unwrap();
    sound.join().unwrap();
}
