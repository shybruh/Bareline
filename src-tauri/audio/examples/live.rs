//! End-to-end check on real devices. Only takes over copies of itself, which
//! play a tone at -80 dB. Every other app is left alone.
use bareline_audio::dsp::eq::BandKind;
use bareline_audio::settings::*;
use bareline_audio::win::{init_thread, sessions, stream::{Capture, Playback}, RATE};
use bareline_audio::{guard, Hub};
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

fn ms(n: u64) { sleep(Duration::from_millis(n)) }

fn tone(freq: f32) {
    let out = Playback::follow_default().unwrap();
    let start = Instant::now();
    let mut n = 0u64;
    while start.elapsed() < Duration::from_secs(50) {
        out.write(100, |buf| for f in buf {
            let s = (n as f64 * freq as f64 * std::f64::consts::TAU / RATE as f64).sin() as f32 * 0.0001;
            n += 1;
            *f = [s, s];
        }).unwrap();
    }
}

fn me(args: &[&str]) -> Child {
    Command::new(std::env::current_exe().unwrap()).args(args).stdin(Stdio::null()).spawn().unwrap()
}

fn hear(cap: &Capture, ms: u64) -> Vec<f32> {
    let end = Instant::now() + Duration::from_millis(ms);
    let mut v = Vec::new();
    while Instant::now() < end { cap.read(50, |f| v.extend(f.iter().map(|x| x[0]))).unwrap(); }
    v
}

fn loudest(x: &[f32]) -> f32 {
    20.0 * x.iter().fold(1e-6f32, |m, s| m.max(s.abs())).log10()
}

fn gain_of(pid: u32) -> f32 {
    sessions::list().unwrap().iter().find(|s| s.pid == pid).map_or(-1.0, |s| s.gain().unwrap())
}

fn state(chat: &str) -> State {
    let ch = |id, name: &str, output: &str| Channel {
        id, name: name.into(), volume: 100.0, muted: false, input: None, output: output.into(), preset: String::new(),
        // Hardly does anything, but enough for Bareline to play the app itself.
        chain: vec![Plugin { kind: "eq".into(), on: true, values: Default::default(), vst: None }],
        bands: vec![UiBand { id: 1, kind: BandKind::Peak, freq: 20.0, gain: 0.1, q: 10.0, on: true }],
    };
    State {
        channels: vec![ch(ChannelId::Game, "Game", "main"), ch(ChannelId::Chat, "Chat", chat), ch(ChannelId::Media, "Media", "main"), ch(ChannelId::Mic, "Mic", "none")],
        main: Main { volume: 100.0, muted: false, output: "default".into() },
        solo: None, listening: false,
        sorted: vec![],
        apps: vec![Assigned { id: "live.exe".into(), name: "Test".into(), channel: ChannelId::Game }],
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("guard") => return guard(args[1].parse().unwrap()),
        // A plugin on a channel, and where running apps would go.
        Some("plugin") => {
            init_thread();
            let folder = std::env::temp_dir().join("bareline-live");
            let (hub, _m) = Hub::start(folder, |_| {});
            let mut st = state("main");
            st.apps.clear();
            st.channels[0].chain = vec![Plugin {
                kind: "vst".into(), on: true, values: Default::default(),
                vst: Some(Vst { key: "live".into(), path: args[1].clone(), name: "Check".into() }),
            }];
            hub.set(st);
            ms(4000);
            let w = hub.world();
            println!("plugins {:?}, slot {}", w.plugins, hub.plugins.slot("live"));
            for a in w.apps { println!("{} -> {:?}", a.id, a.guess); }
            return;
        }
        // What a stream of the app hears, with and without effects. At -80 dB.
        Some("stream") => {
            init_thread();
            let mut a = me(&["tone", "440"]);
            ms(700);
            let app = Capture::app(a.id()).unwrap();
            let (hub, mut mon) = Hub::start(std::env::temp_dir().join("bareline-live"), |_| {});
            let mut listen = hub.listen.lock().unwrap().take().unwrap();
            listen.listen(true);
            let mut check = |what: &str, st: &State| {
                hub.set(st.clone());
                ms(1500);
                // What waited since the last check.
                hear(&app, 300);
                mon.frame();
                while listen.rx.pop().is_ok() {}
                let x = loudest(&hear(&app, 700));
                let mut clip = vec![];
                while let Ok(m) = listen.rx.pop() { clip.push(m.sound[0][0]); }
                let f = mon.frame();
                println!("{what:<14} stream {x:>6.1} dB, clip {:>6.1} dB, meters {:>6.1} and {:>6.1} dB, volume {:e}, replaced {:?}",
                    loudest(&clip), 20.0 * f[0].max(1e-6).log10(), 20.0 * f[8].max(1e-6).log10(), gain_of(a.id()), hub.world().replaced);
            };
            let effects = state("main");
            let mut plain = effects.clone();
            plain.channels[0].chain.clear();
            check("plain", &plain);
            plain.channels[0].volume = 70.7;
            check("fader half", &plain);
            plain.channels[0].muted = true;
            check("muted", &plain);
            plain.channels[0].muted = false;
            check("effects", &effects);
            check("fader again", &plain);
            drop(hub);
            println!("after closing, volume {}", gain_of(a.id()));
            let mut host = me(&["host", "plain"]);
            let mut watch = me(&["guard", &host.id().to_string()]);
            ms(2000);
            print!("in another process {:e}, ", gain_of(a.id()));
            host.kill().unwrap(); host.wait().unwrap();
            let _ = watch.wait();
            println!("killed {}", gain_of(a.id()));
            a.kill().unwrap(); a.wait().unwrap();
            return;
        }
        Some("host") => {
            init_thread();
            let (hub, _m) = Hub::start(std::env::temp_dir().join("bareline-live"), |_| {});
            let mut st = state("main");
            if args.len() > 1 {
                st.channels[0].chain.clear();
                st.channels[0].volume = 70.7;
            }
            hub.set(st);
            return ms(30_000);
        }
        Some("soak") => {
            init_thread();
            let mut a = me(&["tone", "440"]);
            ms(700);
            let (hub, mut mon) = Hub::start(std::env::temp_dir().join("bareline-live"), |_| {});
            let mut st = state("main");
            st.channels[3].input = Some("default".into());
            hub.set(st);
            ms(2000);
            let gaps = || hub.meters.gaps.load(std::sync::atomic::Ordering::Relaxed);
            let before = gaps();
            let mut mic = 0.0f32;
            for _ in 0..40 { ms(1000); mic = mic.max(mon.frame()[6]); }
            println!("dropouts in 40 s: {} (app and mic together), mic peak {:.0} dB", gaps() - before, 20.0 * mic.max(1e-6).log10());
            a.kill().unwrap(); a.wait().unwrap();
            drop(hub);
            return;
        }
        Some("tone") => { init_thread(); return tone(args[1].parse().unwrap()) }
        Some("launcher") => {
            // Makes a sound itself, then starts something else that does.
            init_thread();
            let mut kid = None;
            std::thread::scope(|s| {
                s.spawn(|| { init_thread(); tone(440.0) });
                ms(5000);
                kid = Some(me(&["tone", "1000"]));
            });
            let _ = kid.unwrap().kill();
            return;
        }
        _ => {}
    }
    init_thread();
    let mut a = me(&["tone", "440"]);
    ms(700);
    // The hub runs in its own process here, so it can be killed and measured.
    let mut host = me(&["host"]);
    let mut watch = me(&["guard", &host.id().to_string()]);
    let cap = Capture::app(host.id()).unwrap();
    hear(&cap, 2500);
    println!("app turned down to {:e} (want 1.0407e-4)", gain_of(a.id()));
    let x = hear(&cap, 1000);
    println!("bareline plays 440 Hz at {:.2} dB (want -80)", loudest(&x));
    let worst = x.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
    println!("biggest step {worst:.7} (clean is 0.0000058)");

    host.kill().unwrap(); host.wait().unwrap();
    ms(500);
    println!("bareline killed: app is back to {}", gain_of(a.id()));
    let _ = watch.wait();

    let (hub, mut mon) = Hub::start(std::env::temp_dir().join("bareline-live"), |_| {});
    hub.set(state("main"));
    ms(1500);
    mon.frame(); ms(100);
    let f = mon.frame();
    println!("meter {:.1} dB (want -80), gaps {}", 20.0 * f[0].log10(), hub.meters.gaps.load(std::sync::atomic::Ordering::Relaxed));
    println!("app listed: {:?}", hub.world().apps.iter().find(|a| a.id == "live.exe"));
    a.kill().unwrap(); a.wait().unwrap();
    ms(1200);
    println!("saved volumes put right after closing while quiet: {} (want 1)", bareline_audio::hub::restore_all().unwrap());
    println!("a second time: {} (want 0)", bareline_audio::hub::restore_all().unwrap());
    drop(hub);

    // A captured launcher starts something that is not turned down yet.
    let mut l = me(&["launcher"]);
    let mut host = me(&["host"]);
    let cap = Capture::app(host.id()).unwrap();
    println!("before the launch {:.1} dB", loudest(&hear(&cap, 3000)[96_000..]));
    println!("loudest during it {:.1} dB (one tone is -80, two are -74)", loudest(&hear(&cap, 5000)));
    println!("launcher left alone: {}", gain_of(l.id()));
    host.kill().unwrap(); host.wait().unwrap();
    let _ = l.kill(); let _ = l.wait();
    bareline_audio::hub::restore_all().unwrap();
}
