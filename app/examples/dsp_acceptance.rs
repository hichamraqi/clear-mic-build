#![allow(clippy::needless_range_loop)]
// Reviewer acceptance harness for app/src/dsp_voice.rs (the Light-build pitch/formant stage).
// Drop into app/examples/ and run:  cargo run --release --example dsp_acceptance
// Every check prints PASS/FAIL with its number; exit code 1 if any check fails.
// It uses only the public API: dsp_voice::build(&VoiceConfig) and voicepack::Converter.
use clear_mic::dsp_voice::{self, VoiceConfig, RATE};

const LEVEL_DB: f32 = 3.0;      // the stage must not change loudness by more than this
const DC_LIMIT: f32 = 0.02;     // output DC for a 0.005 input DC
const STEP_RATIO: f32 = 4.0;    // worst step / peak, relative to the input's own, so the level cannot hide a click
const LATENCY_SLACK_MS: f32 = 10.0;

fn run(cfg: &VoiceConfig, x: &[f32]) -> (Vec<f32>, f64) {
    let mut v = dsp_voice::build(cfg).expect("active config must build");
    let mut o = Vec::new();
    let mut a = Vec::with_capacity(x.len());
    let t = std::time::Instant::now();
    for c in x.chunks(v.chunk_samples()) {
        v.convert(c, &mut o).unwrap();
        a.extend_from_slice(&o);
    }
    (a, t.elapsed().as_secs_f64())
}
fn rms(x: &[f32]) -> f32 { (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt() }
fn dc(x: &[f32]) -> f32 { x.iter().sum::<f32>() / x.len() as f32 }
fn peak(x: &[f32]) -> f32 { x.iter().fold(0.0f32, |a, b| a.max(b.abs())) }
fn maxstep(x: &[f32]) -> f32 { let mut m = 0.0f32; for i in 1..x.len() { m = m.max((x[i] - x[i - 1]).abs()); } m }

/// Voiced test signal: F0 120 Hz, formants 650/1300/2600 Hz, syllable envelope, peak 0.15.
fn voiced(n: usize) -> Vec<f32> {
    let mut x = vec![0.0f32; n];
    let (mut p1, mut p2, mut p3) = (0.0f32, 0.0f32, 0.0f32);
    for i in 0..n {
        let t = i as f32 / RATE as f32;
        let env = 0.5 + 0.5 * (2.0 * std::f32::consts::PI * 3.0 * t).sin();
        let src = (2.0 * std::f32::consts::PI * 120.0 * t).sin() + 0.4 * (2.0 * std::f32::consts::PI * 240.0 * t).sin();
        let mut v = src;
        for (f, bw, st) in [(650.0, 90.0, &mut p1), (1300.0, 110.0, &mut p2), (2600.0, 160.0, &mut p3)] {
            let r = (-std::f32::consts::PI * bw / RATE as f32).exp();
            let th = 2.0 * std::f32::consts::PI * f / RATE as f32;
            let y = (1.0 - r) * v + 2.0 * r * th.cos() * *st - r * r * *st;
            *st = y;
            v = y;
        }
        x[i] = v * env;
    }
    let p = peak(&x);
    for v in x.iter_mut() { *v = *v / p.max(1e-9) * 0.15; }
    x
}

fn main() {
    let mut failures = 0usize;
    let secs = 10usize;
    let n = RATE as usize * secs;
    let x = voiced(n);
    // The formant knob was a measured no-op and is no longer part of the active config, so every case that
    // exercises the correction pairs it with a real pitch: a formant-only config now builds nothing at all.
    let cfg_all = [(3, 0), (4, 0), (-4, 0), (2, 0), (3, 20), (-3, -20), (4, 20), (4, 15), (-4, -15)];

    println!("=== level: |gain| <= {LEVEL_DB} dB on voiced input ===");
    for (st, pct) in cfg_all {
        let cfg = VoiceConfig { shift_on: true, pitch_semitones: st, formant_pct: pct };
        let (y, _) = run(&cfg, &x);
        let g = 20.0 * (rms(&y[n / 4..]) / rms(&x[n / 4..])).log10();
        let ok = g.abs() <= LEVEL_DB;
        if !ok { failures += 1; }
        println!("  pitch {st:+} formant {pct:+}%: gain {g:+.2} dB  {}", if ok { "PASS" } else { "FAIL" });
    }

    println!("=== DC: input DC 0.005 must not be amplified (out DC <= {DC_LIMIT}) ===");
    let mut xd = voiced(n);
    for v in xd.iter_mut() { *v += 0.005; }
    for (st, pct) in [(3, 20), (-3, -20), (4, 0), (-4, 0)] {
        let cfg = VoiceConfig { shift_on: true, pitch_semitones: st, formant_pct: pct };
        let (y, _) = run(&cfg, &xd);
        let d = dc(&y[n / 4..]);
        let ok = d.abs() <= DC_LIMIT;
        if !ok { failures += 1; }
        println!("  pitch {st:+} formant {pct:+}%: out DC {d:+.5} peak {:.3}  {}", peak(&y[n / 4..]), if ok { "PASS" } else { "FAIL" });
    }

    println!("=== clicks: level-normalised worst step <= {STEP_RATIO}x the input's own ===");
    let sx = maxstep(&x[n / 4..]) / peak(&x[n / 4..]);
    for (st, pct) in cfg_all {
        let cfg = VoiceConfig { shift_on: true, pitch_semitones: st, formant_pct: pct };
        let (y, _) = run(&cfg, &x);
        let r = (maxstep(&y[n / 4..]) / peak(&y[n / 4..]).max(1e-9)) / sx;
        let ok = r <= STEP_RATIO;
        if !ok { failures += 1; }
        println!("  pitch {st:+} formant {pct:+}%: step {r:.2}x  {}", if ok { "PASS" } else { "FAIL" });
    }

    println!("=== latency: measured vs latency_hint_ms (slack {LATENCY_SLACK_MS} ms) ===");
    // The delay a listener hears is the delay of the envelope, not of the waveform. A shifted output has a
    // different waveform by construction, so correlating raw samples finds whatever alignment fits best and
    // disagrees with itself: 28 ms for one config and 52 ms for another with the same buffer. Rectified and
    // smoothed over 5 ms, the two agree with each other and with the first audible output.
    let env = |v: &[f32]| -> Vec<f32> {
        let w = 240usize;
        let mut e = vec![0.0f32; v.len()];
        let mut acc = 0.0f32;
        for i in 0..v.len() {
            acc += v[i].abs();
            if i >= w { acc -= v[i - w].abs(); }
            e[i] = acc / w as f32;
        }
        e
    };
    let mut s = 12345u32;
    let mut am = vec![0.0f32; n];
    for i in 0..n {
        let t = i as f32 / RATE as f32;
        s = s.wrapping_mul(1664525).wrapping_add(1013904223);
        let nz = (s >> 8) as f32 / 16777216.0 - 0.5;
        am[i] = nz * (0.5 + 0.5 * (2.0 * std::f32::consts::PI * 5.0 * t).sin()) * 0.2;
    }
    for (st, pct) in [(3, 20), (4, 0), (-4, 0)] {
        let cfg = VoiceConfig { shift_on: true, pitch_semitones: st, formant_pct: pct };
        let (y, _) = run(&cfg, &am);
        let (ea, ey) = (env(&am), env(&y));
        let w = 4800usize;
        let c = n / 2;
        let mut best = (0i32, f32::NEG_INFINITY);
        for lag in (0..9600i32).step_by(4) {
            let mut sc = 0.0f32;
            for i in (0..w).step_by(2) { sc += ea[c + i] * ey[c + i + lag as usize]; }
            if sc > best.1 { best = (lag, sc); }
        }
        let lo = (best.0 - 6).max(0);
        let mut fine = best;
        for lag in lo..lo + 12 {
            let mut sc = 0.0f32;
            for i in 0..w { sc += ea[c + i] * ey[c + i + lag as usize]; }
            if sc > fine.1 { fine = (lag, sc); }
        }
        let ms = fine.0 as f32 / RATE as f32 * 1000.0;
        let hint = dsp_voice::build(&cfg).map(|c| c.latency_hint_ms()).unwrap_or(0) as f32;
        let ok = (ms - hint).abs() <= LATENCY_SLACK_MS;
        if !ok { failures += 1; }
        println!("  pitch {st:+} formant {pct:+}%: measured {ms:.1} ms, hint {hint:.0} ms  {}", if ok { "PASS" } else { "FAIL" });
    }

    println!("=== real time factor on this machine (must stay under 0.05 of one core) ===");
    for (st, pct) in cfg_all {
        let cfg = VoiceConfig { shift_on: true, pitch_semitones: st, formant_pct: pct };
        let (_, secs_taken) = run(&cfg, &x);
        let rtf = secs_taken / secs as f64;
        let ok = rtf < 0.05;
        if !ok { failures += 1; }
        println!("  pitch {st:+} formant {pct:+}%: RTF {rtf:.4}  {}", if ok { "PASS" } else { "FAIL" });
    }

    println!("=== off is not this module: build() must return None ===");
    for cfg in [
        VoiceConfig::default(),
        VoiceConfig { shift_on: false, pitch_semitones: 4, formant_pct: 20 },
        VoiceConfig { shift_on: true, pitch_semitones: 0, formant_pct: 0 },
        VoiceConfig { shift_on: true, pitch_semitones: 0, formant_pct: 20 },
    ] {
        let ok = dsp_voice::build(&cfg).is_none();
        if !ok { failures += 1; }
        println!("  {cfg:?}: {}", if ok { "PASS" } else { "FAIL" });
    }

    println!("\n{}", if failures == 0 { "ALL CHECKS PASS".to_string() } else { format!("{failures} CHECK(S) FAILED") });
    if failures > 0 { std::process::exit(1); }
}
