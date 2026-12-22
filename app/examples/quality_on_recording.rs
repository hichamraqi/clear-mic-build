//! Measures the quality chain (A and B, the stages in front of the model) on a real recording.
//!
//! Usage: cargo run --example quality_on_recording -- <48 kHz mono wav> [quiet-window-seconds]
//! It prints, for the quietest window of the file, the level at the hum's own points and in the speech
//! band, with every switch off and with the shipped defaults on, so the difference is the chain's work.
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
    let mut sum = 0f64;
    let mut f = lo;
    while f <= hi {
        sum += energy_at(x, f).powi(2);
        f += 5.;
    }
    10. * sum.max(1e-30).log10()
}
fn rms_db(x: &[f32]) -> f64 {
    let ms = x.iter().map(|&v| (v as f64) * (v as f64)).sum::<f64>() / x.len().max(1) as f64;
    10. * ms.max(1e-30).log10()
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
    let args: Vec<String> = std::env::args().collect();
    let path = args.get(1).ok_or_else(|| anyhow::anyhow!("give a 48 kHz mono wav"))?;
    let window_s: f32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(2.0);
    let mut r = hound::WavReader::open(path)?;
    let spec = r.spec();
    anyhow::ensure!(spec.sample_rate == 48000 && spec.channels == 1, "need 48 kHz mono");
    let input: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => r.samples::<f32>().collect::<Result<Vec<_>, _>>()?,
        hound::SampleFormat::Int => r.samples::<i16>().map(|v| v.map(|s| s as f32 / 32768.)).collect::<Result<Vec<_>, _>>()?,
    };
    // The quietest window: the hum metric belongs to silence, not to the whole file.
    let win = (48000. * window_s) as usize;
    let mut best = 0usize;
    let mut best_db = f64::MAX;
    let mut at = 0usize;
    while at + win <= input.len() {
        let db = rms_db(&input[at..at + win]);
        if db < best_db {
            best_db = db;
            best = at;
        }
        at += 4800;
    }
    let off = Quality { dehum: false, spectral: false, hum_filter: false, ..Quality::default() };
    let ref_out = run(&input, &off);
    let on_out = run(&input, &Quality::default());
    let quiet_ref = &ref_out[best..best + win];
    let quiet_on = &on_out[best..best + win];
    println!("file {path}: {:.1} s, quietest {window_s} s at {:.1} s, {:.1} dBFS", input.len() as f64 / 48000., best as f64 / 48000., best_db);
    for hz in [50., 100., 200., 400.] {
        let a = 20. * energy_at(quiet_ref, hz).log10();
        let b = 20. * energy_at(quiet_on, hz).log10();
        println!("  {hz:>5.0} Hz in silence: {a:8.2} -> {b:8.2} dBFS ({:+.2} dB)", b - a);
    }
    for (lo, hi) in [(300., 3400.), (2000., 8000.)] {
        let a = band_db(quiet_ref, lo, hi);
        let b = band_db(quiet_on, lo, hi);
        println!("  band {lo:>5.0}-{hi:<5.0} in silence: {a:8.2} -> {b:8.2} dB ({:+.2} dB)", b - a);
    }
    // Speech: the loudest 3 s, where A must leave the voice alone.
    let mut loud = 0usize;
    let mut loud_db = f64::MIN;
    let mut at = 0usize;
    let sp = 48000 * 3;
    while at + sp <= input.len() {
        let db = rms_db(&input[at..at + sp]);
        if db > loud_db {
            loud_db = db;
            loud = at;
        }
        at += 4800;
    }
    let a = band_db(&ref_out[loud..loud + sp], 300., 3400.);
    let b = band_db(&on_out[loud..loud + sp], 300., 3400.);
    println!("  speech band 300-3400 in the loudest 3 s: {a:.2} -> {b:.2} dB ({:+.2} dB)", b - a);
    Ok(())
}
