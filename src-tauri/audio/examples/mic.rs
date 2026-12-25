//! Opens a microphone in every way apps do, all at once, and prints how loud
//! each one hears it. Shows which of them go through the mic effect.
use bareline_audio::win::{devices, init_thread, stream::Capture};
use std::time::{Duration, Instant};

fn main() {
    init_thread();
    let id = std::env::args().nth(1).unwrap_or_else(|| devices::default_id(devices::Flow::Input).unwrap());
    let ways = [("normal", false, false), ("call", false, true), ("raw", true, false), ("raw call", true, true)];
    let all: Vec<_> = ways
        .into_iter()
        .map(|(name, raw, call)| {
            let id = id.clone();
            std::thread::spawn(move || {
                init_thread();
                let mic = match Capture::microphone_as(&id, raw, call) {
                    Ok(m) => m,
                    Err(e) => return format!("{name:9} {e}"),
                };
                let (mut out, end) = (format!("{name:9}"), Instant::now() + Duration::from_secs(6));
                while Instant::now() < end {
                    let (mut sum, mut n) = (0.0f64, 1);
                    let stop = Instant::now() + Duration::from_secs(1);
                    while Instant::now() < stop {
                        let _ = mic.read(100, |f| {
                            sum += f.iter().map(|f| (f[0] as f64).powi(2)).sum::<f64>();
                            n += f.len();
                        });
                    }
                    out += &format!(" {:6.1}", 10.0 * (sum / n as f64 + 1e-12).log10());
                }
                out
            })
        })
        .collect();
    for t in all {
        println!("{}", t.join().unwrap());
    }
}
