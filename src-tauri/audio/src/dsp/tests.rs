use super::*;
use crate::settings::{Plugin, UiBand};
use eq::{Band, BandKind};
use std::f32::consts::TAU;

fn sine(freq: f32, db: f32, n: usize) -> Vec<Frame> {
    let a = db_to_gain(db);
    (0..n).map(|i| [a * (TAU * ((freq as f64 * i as f64 / RATE as f64).fract() as f32)).sin(); 2]).collect()
}

fn noise(db: f32, n: usize) -> Vec<Frame> {
    let mut s = 0x1234_5678u32;
    let a = db_to_gain(db);
    (0..n)
        .map(|_| {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            [(s as f32 / u32::MAX as f32 * 2.0 - 1.0) * a; 2]
        })
        .collect()
}

fn rms_db(x: &[Frame]) -> f32 {
    gain_to_db((x.iter().map(|f| f[0] * f[0]).sum::<f32>() / x.len() as f32 * 2.0).sqrt())
}

/// How much of one frequency is in there, as the peak level of a sine in dB.
fn tone_db(x: &[Frame], freq: f32) -> f32 {
    let (mut re, mut im) = (0.0f64, 0.0f64);
    for (i, f) in x.iter().enumerate() {
        let (s, c) = (std::f64::consts::TAU * freq as f64 * i as f64 / RATE as f64).sin_cos();
        re += f[0] as f64 * c;
        im += f[0] as f64 * s;
    }
    gain_to_db(((re * re + im * im).sqrt() * 2.0 / x.len() as f64) as f32)
}

/// Runs in odd-sized blocks, like a real device would.
fn run(fx: &mut dyn Effect, params: &[f32], x: &mut [Frame]) {
    let mut p = [0.0; PARAMS];
    p[..params.len()].copy_from_slice(params);
    fx.set(&p);
    fx.reset();
    for (i, b) in x.chunks_mut(441).enumerate() {
        let (a, b) = b.split_at_mut((i * 37 % 200).min(b.len()));
        fx.process(a);
        fx.process(b);
    }
}

const SEC: usize = 48_000;

fn close(a: f32, b: f32, tolerance: f32) {
    assert!((a - b).abs() <= tolerance, "{a} should be {b} ± {tolerance}");
}

#[test]
fn eq_hits_the_drawn_gain() {
    for (kind, freq, probe, want) in [
        (BandKind::Peak, 1000.0, 1000.0, 6.0),
        (BandKind::Peak, 60.0, 60.0, 6.0),
        (BandKind::Lowshelf, 200.0, 20.0, 6.0),
        (BandKind::Highshelf, 4000.0, 18_000.0, 6.0),
        (BandKind::Lowcut, 1000.0, 100.0, -40.0),
        (BandKind::Highcut, 1000.0, 5000.0, -28.7),
    ] {
        let mut bands = [Band::OFF; eq::MAX_BANDS];
        bands[0] = Band { kind, freq, gain: 6.0, q: 0.71, on: true };
        let mut e = eq::Eq::default();
        e.set(&bands);
        let mut x = sine(probe, -20.0, SEC);
        e.process(&mut x);
        close(rms_db(&x[SEC / 2..]) + 20.0, want, 0.4);
    }
}

#[test]
fn eq_moves_without_clicks() {
    let mut e = eq::Eq::default();
    let mut x = sine(100.0, -12.0, SEC);
    for (i, part) in x.chunks_mut(480).enumerate() {
        let mut bands = [Band::OFF; eq::MAX_BANDS];
        let gain = if i / 10 % 2 == 0 { 12.0 } else { -12.0 };
        bands[0] = Band { kind: BandKind::Peak, freq: 100.0, gain, q: 1.0, on: i % 40 < 30 };
        e.set(&bands);
        e.process(part);
    }
    let jump = x.windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0.0, f32::max);
    // The loudest 100 Hz sine here (0 dB) moves 0.013 per sample.
    assert!(jump < 0.03, "jump of {jump}");
}

#[test]
fn gate_opens_and_closes() {
    let p = [-40.0, 30.0, 2.0, 50.0, 100.0];
    let mut x = sine(500.0, -20.0, SEC);
    x.extend(sine(500.0, -50.0, SEC));
    run(&mut dynamics::Gate::default(), &p, &mut x);
    close(rms_db(&x[SEC / 2..SEC]), -20.0, 0.1);
    // Still open while it holds, then down by the range.
    assert!(rms_db(&x[SEC + 480..SEC + 1400]) > -52.0);
    close(rms_db(&x[SEC * 2 - 4800..]), -80.0, 0.5);
}

#[test]
fn compressor_follows_the_curve() {
    for (db, want) in [(-40.0, -36.0), (-10.0, -18.0 + 8.0 / 4.0 + 4.0)] {
        let mut x = sine(1000.0, db, SEC);
        run(&mut dynamics::Comp::default(), &[-18.0, 4.0, 0.0, 5.0, 100.0, 4.0], &mut x);
        close(rms_db(&x[SEC / 2..]), want, 0.4);
    }
}

#[test]
fn limiter_never_goes_over() {
    let ceiling = db_to_gain(-3.0);
    let mut x = noise(12.0, SEC);
    x.extend(sine(50.0, 10.0, SEC));
    x[SEC / 2] = [8.0, -8.0];
    run(&mut limiter::Limiter::default(), &[-3.0, 80.0], &mut x);
    assert!(peak(&x) <= ceiling, "{} over {ceiling}", peak(&x));
    close(gain_to_db(peak(&x[SEC + 9600..])), -3.0, 0.2);
    // Quiet sound is left alone.
    let mut y = sine(1000.0, -12.0, SEC);
    run(&mut limiter::Limiter::default(), &[-3.0, 80.0], &mut y);
    close(rms_db(&y[4800..]), -12.0, 0.01);
}

#[test]
fn deesser_only_dips_loud_esses() {
    let p = [6500.0, -30.0, 8.0];
    let go = |freq, db| {
        let mut x = sine(freq, db, SEC);
        run(&mut dynamics::Deess::default(), &p, &mut x);
        rms_db(&x[SEC / 2..]) - db
    };
    close(go(6500.0, -10.0), -8.0, 0.3);
    close(go(6500.0, -40.0), 0.0, 0.1);
    close(go(400.0, -10.0), 0.0, 0.3);
}

#[test]
fn auto_level_reaches_the_target() {
    let p = [-16.0, 12.0, 100.0];
    let go = |db| {
        let mut x = sine(300.0, db, SEC * 2);
        run(&mut dynamics::Level::default(), &p, &mut x);
        rms_db(&x[SEC..])
    };
    close(go(-24.0), -16.0, 0.3);
    close(go(-6.0), -16.0, 0.3);
    close(go(-40.0), -28.0, 0.3); // limited by max boost
    close(go(-70.0), -70.0, 0.1); // silence is not boosted
}

#[test]
fn denoise_removes_hiss_and_lines_up_with_dry() {
    // Like a fan: more rumble than hiss. RNNoise takes pure static for an S.
    let mut low = 0.0;
    let hiss: Vec<Frame> = noise(-20.0, SEC * 3)
        .iter()
        .map(|f| {
            low += (f[0] - low) * 0.1;
            [low; 2]
        })
        .collect();
    let mut x = hiss.clone();
    run(&mut denoise::Denoise::default(), &[100.0], &mut x);
    let gone = rms_db(&hiss[SEC * 2..]) - rms_db(&x[SEC * 2..]);
    assert!(gone > 30.0, "only {gone} dB quieter");

    // At 0% it is a pure delay; at 100% a click must land in the same place.
    let at = |amount: f32| {
        let mut x = vec![[0.0; 2]; 4800];
        x[1000] = [0.9; 2];
        run(&mut denoise::Denoise::default(), &[amount], &mut x);
        x.iter().enumerate().max_by(|a, b| a.1[0].abs().total_cmp(&b.1[0].abs())).unwrap().0 as i32
    };
    assert_eq!(at(0.0), 1000 + 960);
    assert!((at(100.0) - at(0.0)).abs() <= 2, "{} vs {}", at(100.0), at(0.0));
}

#[test]
fn saturation_matches_the_drawn_curve() {
    let mut x = sine(200.0, -30.0, SEC);
    run(&mut saturation::Saturation::default(), &[6.0, 0.0, 100.0], &mut x);
    close(rms_db(&x[SEC / 2..]), -24.0, 0.2);
    let mut loud = sine(200.0, 0.0, SEC);
    run(&mut saturation::Saturation::default(), &[24.0, 0.0, 100.0], &mut loud);
    assert!(peak(&loud) <= 1.0);
    // Aliasing: 5 kHz driven hard folds its 9th harmonic to 3 kHz.
    let mut high = sine(5000.0, 0.0, SEC);
    run(&mut saturation::Saturation::default(), &[18.0, 0.0, 100.0], &mut high);
    assert!(tone_db(&high, 3000.0) < -30.0, "{}", tone_db(&high, 3000.0));
}

#[test]
fn reverb_decays_on_time() {
    let mut x = noise(-12.0, SEC / 10);
    x.resize(SEC * 3, [0.0; 2]);
    run(&mut reverb::Reverb::default(), &[50.0, 1.0, 100.0], &mut x);
    let early = rms_db(&x[SEC * 2 / 10..SEC * 3 / 10]);
    let later = rms_db(&x[SEC * 7 / 10..SEC * 8 / 10]);
    // 60 dB per second, a bit faster for the damped highs.
    let drop = early - later;
    assert!((28.0..45.0).contains(&drop), "fell {drop} dB in half a second");
    assert!(rms_db(&x[..SEC / 2]) < 0.0);
}

#[test]
fn pitch_moves_notes() {
    let mut x = sine(440.0, -12.0, SEC * 2);
    run(&mut pitch::Pitch::default(), &[12.0, 0.0], &mut x);
    let tail = &x[SEC..];
    assert!(tone_db(tail, 880.0) > tone_db(tail, 440.0) + 30.0);
    let mut x = noise(-12.0, SEC * 2);
    let before = rms_db(&x);
    run(&mut pitch::Pitch::default(), &[0.0, 0.0], &mut x);
    close(rms_db(&x[SEC..]), before, 1.5);
}

fn plugin(kind: &str, on: bool, values: &[(&str, f32)]) -> Plugin {
    Plugin { kind: kind.into(), on, values: values.iter().map(|(k, v)| (k.to_string(), *v)).collect(), vst: None }
}

#[test]
fn rack_switches_without_clicks_and_survives_anything() {
    let mut rack = Rack::default();
    let all = |on: bool, rev: bool| {
        let mut v = vec![
            plugin("denoise", on, &[("amount", 0.0)]),
            plugin("gate", on, &[("threshold", -60.0), ("range", 30.0), ("attack", 1.0), ("hold", 0.0), ("release", 10.0)]),
            plugin("eq", on, &[]),
            plugin("comp", on, &[("threshold", -20.0), ("ratio", 4.0), ("knee", 6.0), ("attack", 1.0), ("release", 10.0), ("makeup", 6.0)]),
            plugin("deess", on, &[("freq", 6000.0), ("threshold", -30.0), ("range", 10.0)]),
            plugin("level", on, &[("target", -16.0), ("boost", 12.0), ("speed", 50.0)]),
            plugin("saturation", on, &[("drive", 12.0), ("tone", 50.0), ("mix", 50.0)]),
            plugin("reverb", on, &[("size", 50.0), ("decay", 2.0), ("mix", 30.0)]),
            plugin("pitch", on, &[("pitch", 3.0), ("formant", -2.0)]),
            plugin("limiter", on, &[("ceiling", -1.0), ("release", 50.0)]),
        ];
        if rev { v.reverse() }
        let bands = [UiBand { id: 1, kind: BandKind::Peak, freq: 300.0, gain: 6.0, q: 1.0, on: true }];
        Chain::new(&v, &bands, |_| 0)
    };
    let mut x = noise(6.0, SEC * 2);
    for (i, part) in x.chunks_mut(700).enumerate() {
        rack.set(&all(i % 7 != 0, i % 11 == 0));
        rack.process(part, |_, _, _| {});
    }
    assert!(x.iter().flatten().all(|s| s.is_finite() && s.abs() < 100.0));

    // Bypass is bit-exact.
    let mut rack = Rack::default();
    rack.set(&all(false, false));
    let mut y = sine(440.0, -6.0, 4800);
    let before = y.clone();
    rack.process(&mut y, |_, _, _| {});
    assert_eq!(y, before);

    // Toggling one effect on a steady tone.
    let mut rack = Rack::default();
    let mut y = sine(200.0, -20.0, SEC);
    for (i, part) in y.chunks_mut(480).enumerate() {
        rack.set(&Chain::new(&[plugin("comp", i / 20 % 2 == 0, &[("ratio", 1.0), ("makeup", 6.0), ("attack", 5.0), ("release", 5.0)])], &[], |_| 0));
        rack.process(part, |_, _, _| {});
    }
    let jump = y.windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0.0, f32::max);
    assert!(jump < 0.0065, "jump of {jump}"); // 0.0052 is the loud tone itself
}


#[test]
fn preamp_matches_what_was_measured() {
    // Drive in dB, level in dB, then the level of the 2nd and 3rd harmonic
    // measured from a plugin of this kind.
    for (drive, level, second, third) in [(20.0, -18.0, -70.0, -87.8), (20.0, 0.0, -52.0, -51.7), (40.0, -18.0, -49.9, -47.7)] {
        let mut p = preamp::Preamp::default();
        p.set(&[drive, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        p.reset();
        let w = std::f64::consts::TAU * 1000.0 / RATE as f64;
        let mut x: Vec<Frame> = (0..48_000).map(|i| [(w * i as f64).sin() as f32 * db_to_gain(level); 2]).collect();
        x.chunks_mut(BLOCK).for_each(|b| p.process(b));
        let at = |k: f64| {
            let (mut a, mut b) = (0.0, 0.0);
            for (i, f) in x[24_000..].iter().enumerate() {
                a += f[0] as f64 * (w * k * i as f64).sin();
                b += f[0] as f64 * (w * k * i as f64).cos();
            }
            20.0 * (a.hypot(b) / 12_000.0).log10() as f32
        };
        let one = at(1.0);
        assert!((one - level).abs() < 0.3, "{drive} {level}: level {one}");
        assert!((at(2.0) - one - second).abs() < 2.5, "{drive} {level}: second {}", at(2.0) - one);
        assert!((at(3.0) - one - third).abs() < 2.5, "{drive} {level}: third {}", at(3.0) - one);
    }
}

#[test]
fn a_plugin_runs_in_its_place_and_a_missing_one_is_skipped() {
    struct Half;
    impl crate::vst::Processor for Half {
        fn process(&mut self, block: &mut [Frame]) {
            block.iter_mut().for_each(|f| *f = f.map(|s| s / 2.0));
        }
    }
    use crate::settings::{Chain, Plugin, Vst};
    let slot = crate::vst::plug_in(Box::new(Half));
    let one = |key: &str| Plugin {
        kind: "vst".into(),
        on: true,
        values: Default::default(),
        vst: Some(Vst { key: key.into(), path: String::new(), name: String::new() }),
    };
    let chain = Chain::new(&[one("gone"), one("half")], &[], |k| if k == "half" { slot } else { 0 });
    assert!(chain.uses_vst());
    let mut rack = Rack::default();
    rack.set(&chain);
    let mut last = [0.0; 2];
    let mut go = |rack: &mut Rack| {
        for _ in 0..10 {
            let mut b = [[0.8; 2]; BLOCK];
            rack.process(&mut b, |_, _, _| {});
            // Never a jump, whatever comes or goes.
            for f in b {
                assert!(last[0] == 0.0 || (f[0] - last[0]).abs() < 0.01);
                last = f;
            }
        }
        last[0]
    };
    assert!((go(&mut rack) - 0.4).abs() < 1e-6);
    let mut off = chain;
    off.on = [false; crate::settings::EFFECTS];
    rack.set(&off);
    assert!((go(&mut rack) - 0.8).abs() < 1e-6);
    crate::vst::unplug(slot);
}

#[test]
fn compressor_can_ignore_bass() {
    // Reduction of a loud tone, 20 dB over the threshold at 4:1.
    let cut = |hz: f32, lows: f32| {
        let mut c = dynamics::Comp::default();
        c.set(&[-20.0, 4.0, 0.0, 5.0, 100.0, 0.0, lows]);
        c.reset();
        let mut x: Vec<Frame> = (0..48_000).map(|i| [(i as f32 * hz / RATE * std::f32::consts::TAU).sin(); 2]).collect();
        x.chunks_mut(BLOCK).for_each(|b| c.process(b));
        c.gain_db()
    };
    assert!((cut(50.0, 20.0) + 15.0).abs() < 0.7, "off: {}", cut(50.0, 20.0));
    // 10 dB quieter to the compressor, so 7.5 dB less reduction.
    assert!((cut(50.0, 150.0) + 7.5).abs() < 1.0, "bass: {}", cut(50.0, 150.0));
    assert!((cut(2000.0, 150.0) + 15.0).abs() < 0.7, "voice: {}", cut(2000.0, 150.0));
}
