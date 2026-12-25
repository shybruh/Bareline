//! Checks real plugins: `vst scan`, `vst try <path>...`, `vst measure <path> name=value...`
use bareline_audio::dsp::{Frame, BLOCK, RATE};
use bareline_audio::vst::{self, vst2::Vst2, Instance, Processor};
use std::time::Instant;

fn tone(p: &mut dyn Processor, hz: f32, level: f32) -> Vec<f32> {
    let n = RATE as usize;
    let mut out = Vec::with_capacity(n);
    for at in (0..n).step_by(BLOCK) {
        let mut b = [[0.0; 2]; BLOCK];
        for (i, f) in b.iter_mut().enumerate() {
            *f = [((at + i) as f64 * hz as f64 / RATE as f64 * std::f64::consts::TAU).sin() as f32 * level; 2];
        }
        p.process(&mut b);
        out.extend(b.iter().map(|f| f[0]));
    }
    out.split_off(n / 2)
}

/// Level of one frequency. Exact for whole numbers of Hz that are even.
fn level(x: &[f32], hz: f32) -> f32 {
    let w = std::f64::consts::TAU * hz as f64 / RATE as f64;
    let (mut a, mut b) = (0.0, 0.0);
    for (i, s) in x.iter().enumerate() {
        a += *s as f64 * (w * i as f64).sin();
        b += *s as f64 * (w * i as f64).cos();
    }
    (2.0 * a.hypot(b) / x.len() as f64) as f32
}
fn db(x: f32) -> f32 { 20.0 * x.max(1e-9).log10() }

pub fn measure(p: &mut dyn Processor) {
    print!("response:");
    for hz in [20.0, 30.0, 40.0, 60.0, 80.0, 100.0, 160.0, 250.0, 500.0, 1000.0, 2000.0, 3350.0, 5000.0, 8000.0, 12000.0, 16000.0, 20000.0] {
        print!(" {hz}:{:.2}", db(level(&tone(p, hz, 0.01), hz) / 0.01));
    }
    println!();
    for hz in [100.0, 1000.0] {
        for l in [-36.0f32, -24.0, -18.0, -12.0, -6.0, -3.0, 0.0] {
            let x = tone(p, hz, 10f32.powf(l / 20.0));
            let one = level(&x, hz);
            let dc = x.iter().sum::<f32>() / x.len() as f32;
            print!("{hz} Hz {l} dB: gain {:.2}, harmonics", db(one) - l);
            for h in 2..=7 { print!(" {:.1}", db(level(&x, hz * h as f32) / one)); }
            println!("  dc {:.1}", db(dc.abs()));
        }
    }
}

fn unbase64(s: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let (mut bits, mut n) = (0u32, 0);
    for c in s.bytes().filter(|c| *c != b'=') {
        let v = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/".iter().position(|x| *x == c).unwrap() as u32;
        bits = bits << 6 | v;
        n += 6;
        if n >= 8 { n -= 8; out.push((bits >> n) as u8); }
    }
    out
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args[0].as_str() {
        "scan" => {
            let t = Instant::now();
            let all = vst::scan::all();
            println!("{} plugins in {:?}", all.len(), t.elapsed());
            for f in all { println!("{} {}  {}", f.format, f.name, f.path); }
        }
        "--plugin-kind" => vst::kind::answer(&args[1]),
        // Runs every installed plugin for a moment.
        "kinds" => {
            use vst::kind::{ask, Kinds};
            let (t, all, exe) = (Instant::now(), vst::scan::all(), std::env::current_exe().unwrap());
            let mut kinds = Kinds::open(args[1].clone().into());
            let new: Vec<_> = all.iter().filter(|p| kinds.of(p).is_none()).cloned().collect();
            kinds.learn(&new, |path| ask(&exe, "--plugin-kind", path));
            kinds.save(&all).unwrap();
            println!("asked {} of {} in {:?}", new.len(), all.len(), t.elapsed());
            for f in all { println!("{:?} {} {}", kinds.of(&f).unwrap(), f.format, f.name); }
        }
        // Compares an Equalizer APO config with our own effects from a file
        // holding a channel's chain and bands.
        "compare" => {
            use bareline_audio::dsp::Rack;
            use bareline_audio::link::MicSettings;
            struct Many(Vec<Box<dyn Processor>>);
            impl Processor for Many {
                fn process(&mut self, b: &mut [Frame]) { self.0.iter_mut().for_each(|p| p.process(b)) }
            }
            struct Ours(Rack);
            impl Processor for Ours {
                fn process(&mut self, b: &mut [Frame]) { self.0.process(b, |_, _, _| {}) }
            }
            let mut keep = Vec::new();
            let mut old = Vec::new();
            for line in std::fs::read_to_string(&args[1]).unwrap().lines().filter(|l| l.starts_with("VSTPlugin:")) {
                let mut words = Vec::new();
                for (i, part) in line.split('"').enumerate() {
                    if i % 2 == 1 { words.push(part.to_owned()) } else { words.extend(part.split_whitespace().map(String::from)) }
                }
                let mut p = Vst2::load(&words[2], None).unwrap();
                let names = p.params();
                for pair in words[3..].chunks(2) {
                    if pair[0] == "ChunkData" { p.restore(&unbase64(&pair[1])); }
                    else { p.set_param(names.iter().position(|n| n.0 == pair[0]).unwrap(), pair[1].parse().unwrap()); }
                }
                println!("old: {}", words[2]);
                old.push(p.processor().unwrap());
                keep.push(p);
            }
            let s: MicSettings = serde_json::from_slice(&std::fs::read(&args[2]).unwrap()).unwrap();
            let mut rack = Rack::default();
            rack.set(&s.chain());
            let (mut a, mut b) = (Many(old), Ours(rack));
            for l in [-60.0f32, -40.0, -34.0, -28.0, -22.0, -16.0, -10.0, -4.0] {
                print!("{l} dB:");
                for hz in [40.0, 70.0, 100.0, 160.0, 300.0, 530.0, 1000.0, 2000.0, 3350.0, 6000.0, 12000.0] {
                    let g = 10f32.powf(l / 20.0);
                    let (x, y) = (db(level(&tone(&mut a, hz, g), hz) / g), db(level(&tone(&mut b, hz, g), hz) / g));
                    print!("  {hz}: {x:.1}/{y:.1}");
                }
                println!();
            }
            // How fast it turns down and lets go: a burst after quiet.
            for (name, p) in [("old", &mut a as &mut dyn Processor), ("new", &mut b)] {
                tone(p, 1000.0, 0.003);
                let mut x = Vec::new();
                for at in 0..100 {
                    let g = if (20..50).contains(&at) { 0.2 } else { 0.003 };
                    let mut b = [[0.0; 2]; BLOCK];
                    for (i, f) in b.iter_mut().enumerate() { *f = [((at * BLOCK + i) as f32 * 1000.0 / RATE * std::f32::consts::TAU).sin() * g; 2]; }
                    p.process(&mut b);
                    x.push(db(level(&b.map(|f| f[0]), 1000.0) / g));
                }
                println!("{name} burst: {:?}", x.iter().skip(18).step_by(3).map(|v| (v * 10.0).round() / 10.0).collect::<Vec<_>>());
            }
        }
        // Loads through the real host, shows windows, and comes back later.
        "host" => {
            use bareline_audio::vst::{Plugins, Want};
            let ms = |n| std::thread::sleep(std::time::Duration::from_millis(n));
            let folder = std::path::PathBuf::from(&args[1]);
            let all: Vec<Want> = args[2..].iter().enumerate()
                .map(|(i, p)| Want { key: format!("key-{i}"), path: p.clone(), title: format!("Check {i}") }).collect();
            for round in 0..2 {
                let host = Plugins::start(folder.clone(), || {});
                host.want(all.clone());
                ms(3500);
                println!("round {round}: {:?}", host.status());
                all.iter().for_each(|w| host.open(&w.key));
                ms(if round == 0 { 9000 } else { 1500 });
                // Still making sound with the window open?
                for w in &all {
                    let mut b = [[0.1; 2]; BLOCK];
                    println!("{} runs: {}", w.key, vst::process(host.slot(&w.key), &mut b));
                }
                host.want(vec![]);
                ms(500);
                println!("after removing: {:?}", host.status());
                drop(host);
                let mut files: Vec<_> = std::fs::read_dir(&folder).unwrap().flatten().map(|f| (f.file_name(), f.metadata().unwrap().len())).collect();
                files.sort();
                println!("files: {files:?}");
            }
            std::fs::write(folder.join("key-0.crash"), b"").unwrap();
            let host = Plugins::start(folder.clone(), || {});
            host.want(all.clone());
            ms(2500);
            println!("with a crash note: {:?}", host.status());
            host.retry("key-0");
            ms(1000);
            println!("tried again: {:?}", host.status());
        }
        "measure" => {
            let mut p = Vst2::load(&args[1], None).unwrap();
            let names = p.params();
            for a in &args[2..] {
                let (k, v) = a.split_once('=').unwrap();
                let i = names.iter().position(|(n, _)| n == k).unwrap_or_else(|| panic!("no {k} in {names:?}"));
                p.set_param(i, v.parse().unwrap());
            }
            println!("{:?}", p.params());
            measure(&mut *p.processor().unwrap());
        }
        "try" => for path in &args[1..] {
            let t = Instant::now();
            let mut p = match vst::load(path, None) { Ok(p) => p, Err(e) => { println!("{path}: {e:?}"); continue } };
            let load = t.elapsed();
            let mut s = p.processor().unwrap();
            let t = Instant::now();
            let x = tone(&mut *s, 1000.0, 0.1);
            let took = t.elapsed();
            let state = p.state();
            drop(s); drop(p);
            let again = vst::load(path, Some(&state)).map(|p| p.state().len());
            println!("{path}: loaded in {load:?}, 1 s of sound in {took:?}, 1 kHz {:.2} dB, state {} bytes, again {again:?}", db(level(&x, 1000.0) / 0.1), state.len());
        },
        _ => {}
    }
    let _: Option<Frame> = None;
}
