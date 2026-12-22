//! Two measurements for the reviewer and for the charger observation:
//!  1. how long the chain takes to let go after 60 s of a polluted input (per-second attenuation on a clean tail);
//!  2. cumulative attenuation per stage during confident speech, and the energy of the first 30 ms of an onset.
//! Usage: cargo run --release --example quality_stage_probe -- <48 kHz mono wav>
use clear_mic::quality::{Chain, Quality};

fn energy_at(x: &[f32], hz: f32) -> f64 {
    let (mut re, mut im) = (0f64, 0f64);
    for (i, &v) in x.iter().enumerate() {
        let p = 2. * std::f64::consts::PI * hz as f64 * i as f64 / 48000.;
        re += v as f64 * p.cos();
        im -= v as f64 * p.sin();
    }
    (re * re + im * im).sqrt() / x.len().max(1) as f64
}
fn band_db(x: &[f32], lo: f32, hi: f32) -> f64 {
    let mut s = 0f64;
    let mut f = lo;
    while f <= hi { s += energy_at(x, f).powi(2); f += 5.; }
    10. * s.max(1e-30).log10()
}
fn rms_db(x: &[f32]) -> f64 {
    let ms = x.iter().map(|&v| (v as f64) * (v as f64)).sum::<f64>() / x.len().max(1) as f64;
    10. * ms.max(1e-30).log10()
}
/// A ground-loop charger as the user describes it: the 50 Hz series plus its broadband buzz.
fn charger_noise(n: usize, amp: f64) -> Vec<f32> {
    let mut seed = 0x1234_5678u64;
    (0..n).map(|i| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let white = ((seed >> 33) as f64 / (1u64 << 31) as f64 - 0.5) * 2.;
        let t = i as f64 / 48000.;
        let series: f64 = (1..=12).map(|k| (2. * std::f64::consts::PI * 50. * k as f64 * t).sin() / k as f64).sum();
        (amp * (0.5 * series + 0.35 * white)) as f32
    }).collect()
}
fn run(input: &[f32], q: &Quality) -> Vec<f32> {
    let mut c = Chain::new(q, 2);
    let mut out = Vec::with_capacity(input.len());
    for chunk in input.chunks(480) {
        let mut f = [0f32; 480];
        f[..chunk.len()].copy_from_slice(chunk);
        let mut o = [0f32; 480];
        c.pre(&f, &mut o);
        out.extend_from_slice(&o[..chunk.len()]);
    }
    out
}
fn main() -> anyhow::Result<()> {
    let path = std::env::args().nth(1).ok_or_else(|| anyhow::anyhow!("give a 48 kHz mono wav"))?;
    let mut r = hound::WavReader::open(&path)?;
    let spec = r.spec();
    anyhow::ensure!(spec.sample_rate == 48000 && spec.channels == 1, "need 48 kHz mono");
    let clean: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => r.samples::<f32>().collect::<Result<Vec<_>, _>>()?,
        hound::SampleFormat::Int => r.samples::<i16>().map(|v| v.map(|s| s as f32 / 32768.)).collect::<Result<Vec<_>, _>>()?,
    };
    let quiet = rms_db(&clean).round();
    println!("file {path}: {:.1} s, whole-file {:.1} dBFS", clean.len() as f64 / 48000., quiet);

    // ---- 1. the latch: 60 s polluted, then the source is removed ----
    let dirty_s = 60usize.min(clean.len() / 48000 - 20);
    let cut = dirty_s * 48000;
    let n = charger_noise(clean.len(), 0.05);
    let mut mixed = clean.clone();
    for i in 0..cut { mixed[i] += n[i]; }
    let off = Quality { dehum: false, spectral: false, hum_filter: false, presence_eq: false, ..Quality::default() };
    let r0 = run(&mixed, &off);
    let r1 = run(&mixed, &Quality::default());
    println!("\n== recovery after {} s of a 50 Hz series + buzz, measured on the clean tail ==", dirty_s);
    println!("   t(s)  100Hz atten   300-3400 atten   in dBFS");
    let mut recovered_at = None;
    for sec in (dirty_s..(clean.len() / 48000)).step_by(2) {
        let a = sec * 48000;
        let b = ((sec + 1) * 48000).min(clean.len());
        if b - a < 24000 { break; }
        let (x, y) = (&r0[a..b], &r1[a..b]);
        let h = band_db(y, 100., 100.) - band_db(x, 100., 100.);
        let s = band_db(y, 300., 3400.) - band_db(x, 300., 3400.);
        let level = rms_db(&clean[a..b]);
        println!("   {sec:>4}   {h:8.2} dB     {s:8.2} dB      {level:7.1}");
        if recovered_at.is_none() && s > -1.5 && sec > dirty_s + 1 { recovered_at = Some(sec - dirty_s); }
    }
    match recovered_at {
        Some(t) => println!("   the speech band is back within 1.5 dB of its no-chain value {t} s after the source is removed"),
        None => println!("   the speech band did not come back within 1.5 dB inside the clean tail"),
    }

    // ---- 2. per-stage cumulative attenuation during confident speech ----
    println!("\n== cumulative attenuation vs the no-chain run, over confident-speech frames ==");
    let mut vad = clear_mic::vad::Vad::new(Default::default());
    let mut speech: Vec<usize> = Vec::new();
    let mut onsets: Vec<usize> = Vec::new();
    for (i, chunk) in clean.chunks(480).enumerate() {
        if chunk.len() < 480 { break; }
        let mut f = [0f32; 480];
        f.copy_from_slice(chunk);
        let v = vad.process(&f);
        if v.speech && v.confidence > 0.5 { speech.push(i); }
        if v.onset { onsets.push(i); }
    }
    println!("   confident-speech frames: {} of {} ({:.0} %), onsets: {}", speech.len(), clean.len() / 480, 100. * speech.len() as f64 / (clean.len() / 480) as f64, onsets.len());
    let configs: [(&str, Quality); 5] = [
        ("hum filter only", Quality { dehum: false, spectral: false, presence_eq: false, hum_filter: true, ..Quality::default() }),
        ("+ A (dehum)", Quality { dehum: true, spectral: false, presence_eq: false, hum_filter: true, ..Quality::default() }),
        ("+ B (spectral)", Quality { dehum: true, spectral: true, presence_eq: false, hum_filter: true, ..Quality::default() }),
        ("+ presence EQ (defaults)", Quality::default()),
        ("defaults, comfort noise off", Quality { comfort_noise: false, ..Quality::default() }),
    ];
    let base = run(&clean, &off);
    for (name, q) in configs {
        let out = run(&clean, &q);
        let mut atten: Vec<f64> = Vec::new();
        for &f in &speech {
            let a = f * 480;
            let b = a + 480;
            let d = band_db(&out[a..b], 300., 3400.) - band_db(&base[a..b], 300., 3400.);
            if d.is_finite() { atten.push(d); }
        }
        atten.sort_by(|x, y| x.partial_cmp(y).unwrap());
        let p = |q: f64| atten[((atten.len() as f64 - 1.) * q) as usize];
        // onset: the first 30 ms (three frames) of each onset frame, relative to the no-chain run
        let mut on: Vec<f64> = Vec::new();
        for &f in &onsets {
            let a = f * 480;
            let b = (a + 1440).min(base.len());
            if b - a < 1440 { continue; }
            on.push(rms_db(&out[a..b]) - rms_db(&base[a..b]));
        }
        on.sort_by(|x, y| x.partial_cmp(y).unwrap());
        let on_med = if on.is_empty() { f64::NAN } else { on[on.len() / 2] };
        println!("   {name:<26} p50 {:6.2}  p95 {:6.2}  max {:6.2} dB | onset30ms {:+.2} dB", p(0.5), p(0.95), p(1.0), on_med);
    }
    Ok(())
}
