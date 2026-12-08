//! Per-chunk latency bench for the ONNX engine, the same measurement style as
//! voice/bench/bench.py and the Deadline guard in app/src/voice_stage.rs:
//! time each convert() call for one 160 ms chunk and report mean/p95/max/RTF.

use clear_mic_engine::{parse_profile, Engine, SR_IN};
use std::time::Instant;

fn main() {
    let dir = std::env::var("RVC_ONNX_DIR").unwrap_or_else(|_| "/home/sandbox/onnx-out".into());
    // Model id selects the profile (window + contentvec variant), same as the
    // pack's model_id does through the factory.
    let model_id =
        std::env::var("RVC_ONNX_MODEL").unwrap_or_else(|_| "rvc-v2-40k-onnx-w560".into());
    let seconds: usize = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(15);
    let profile = match parse_profile(&model_id) {
        Some(p) => p,
        None => {
            eprintln!("cannot parse model id {model_id}");
            std::process::exit(1);
        }
    };
    let netg = match std::fs::read(format!("{dir}/netg.onnx")) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("netg.onnx: {e}");
            std::process::exit(1);
        }
    };
    let mut eng = match Engine::load_profile(&dir, &profile, &netg) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("load failed: {e}");
            std::process::exit(1);
        }
    };
    println!("model {model_id}, pitch tracker: {}", eng.pitch_name());
    // synthetic speech-like signal: formant sweep + harmonics + light noise
    let total = seconds * SR_IN;
    let mut sig = vec![0f32; total];
    let mut phase = 0f32;
    let mut nz: u32 = 12345;
    for (i, s) in sig.iter_mut().enumerate() {
        let t = i as f32 / SR_IN as f32;
        let f0 = 120.0 + 60.0 * (2.0 * std::f32::consts::PI * 0.5 * t).sin();
        phase += 2.0 * std::f32::consts::PI * f0 / SR_IN as f32;
        nz = nz.wrapping_mul(1664525).wrapping_add(1013904223);
        let noise = (nz >> 8) as f32 / 16777216.0 - 0.5;
        *s = 0.3 * phase.sin() + 0.15 * (2.0 * phase).sin() + 0.05 * (3.0 * phase).sin()
            + 0.04 * noise;
    }
    let chunk = SR_IN * 160 / 1000;
    let mut times = Vec::new();
    let mut out = Vec::new();
    let mut i = 0;
    while i + chunk <= total {
        let t = Instant::now();
        if let Err(e) = eng.convert(&sig[i..i + chunk], &mut out) {
            eprintln!("convert failed: {e}");
            std::process::exit(1);
        }
        times.push(t.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(out.len(), chunk);

        i += chunk;
    }
    let rms = (out.iter().map(|v| v * v).sum::<f32>() / out.len().max(1) as f32).sqrt();
    let bad = out.iter().filter(|v| !v.is_finite()).count();
    let peak = out.iter().fold(0f32, |a, &b| a.max(b.abs()));
    println!("last chunk: rms {rms:.4}  peak {peak:.4}  non-finite {bad}");
    let mut sorted = times.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mean = times.iter().sum::<f64>() / times.len() as f64;
    let p95 = sorted[(sorted.len() as f64 * 0.95) as usize - 1];
    let warm_mean = times.iter().skip(1).sum::<f64>() / (times.len() - 1) as f64;
    println!("chunks: {} of {} ms", times.len(), chunk * 1000 / SR_IN);
    println!("per chunk ms: mean {:.1}  p95 {:.1}  max {:.1}", mean, p95, sorted[sorted.len() - 1]);
    println!("first call (cold) ms: {:.1}", times[0]);
    println!("RTF (mean, warm): {:.3}", warm_mean / 160.0);
}
