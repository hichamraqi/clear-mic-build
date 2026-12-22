//! The DPDFNet path against the reference implementation and against the DFN3 path it sits next to.
//!
//! The model test needs ONNX Runtime on the machine that runs it (`ORT_DYLIB_PATH` or the library next
//! to the test binary), so it is `#[ignore]`d: CI without the library still runs the rest, and the
//! measurements below were made on a machine that has it.
use clear_mic::denoise::{self, Model, Dpdfnet};
use clear_mic::{Denoiser, Factory, FRAME};

const NOISY: &[u8] = include_bytes!("fixtures/dpdfnet_noisy_1s.f32");
const CLEAN: &[u8] = include_bytes!("fixtures/dpdfnet_clean_1s.f32");

fn samples(bytes: &[u8]) -> Vec<f32> {
    bytes.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
}

/// The lag, in samples, where the energy of `out` best matches the energy of `input`.
///
/// A literal impulse is the one thing a denoiser is built to remove, so the delay is measured on what
/// does come through: the onset of speech. Energy is compared in 5 ms blocks, which is finer than one
/// hop, and the answer is quantised to that block.
fn measured_delay(out: &[f32], input: &[f32], _span: usize) -> usize {
    const BLOCK: usize = 240;
    let n = out.len().min(input.len()) / BLOCK;
    let energy = |x: &[f32]| -> Vec<f64> { (0..n).map(|b| x[b * BLOCK..(b + 1) * BLOCK].iter().map(|v| (*v as f64) * (*v as f64)).sum::<f64>()).collect() };
    let (eo, ei) = (energy(out), energy(input));
    let mut best = (0usize, f64::MIN);
    for lag in 0..=(n / 2) {
        let m = n - lag;
        let (mut sa, mut sb, mut saa, mut sbb, mut sab) = (0f64, 0f64, 0f64, 0f64, 0f64);
        for i in 0..m {
            let (a, b) = (eo[lag + i], ei[i]);
            sa += a; sb += b; saa += a * a; sbb += b * b; sab += a * b;
        }
        let (m, sa, sb) = (m as f64, sa, sb);
        let cov = sab / m - (sa / m) * (sb / m);
        let score = cov / ((saa / m - (sa / m).powi(2)).max(1e-30).sqrt() * (sbb / m - (sb / m).powi(2)).max(1e-30).sqrt());
        if score > best.1 { best = (lag, score) }
    }
    best.0 * BLOCK
}

fn snr(estimate: &[f32], reference: &[f32]) -> f64 {
    let (mut num, mut den) = (0f64, 0f64);
    for (e, r) in estimate.iter().zip(reference.iter()) {
        num += (*r as f64) * (*r as f64);
        let d = *r as f64 - *e as f64;
        den += d * d;
    }
    10. * (num / den.max(1e-30)).log10()
}

fn correlation(a: &[f32], b: &[f32]) -> f64 {
    let n = a.len().min(b.len()) as f64;
    let (mut sa, mut sb, mut saa, mut sbb, mut sab) = (0f64, 0f64, 0f64, 0f64, 0f64);
    for (x, y) in a.iter().zip(b.iter()) {
        let (x, y) = (*x as f64, *y as f64);
        sa += x; sb += y; saa += x * x; sbb += y * y; sab += x * y;
    }
    let cov = sab / n - (sa / n) * (sb / n);
    let (va, vb) = (saa / n - (sa / n).powi(2), sbb / n - (sb / n).powi(2));
    cov / (va.max(1e-30).sqrt() * vb.max(1e-30).sqrt())
}

/// The whole point of the model: the same speech comes out, with less noise. Measured on 1 s of Arabic
/// speech from the model's own evaluation set, resampled to 48 kHz.
#[test]
#[ignore = "needs ONNX Runtime on the machine (ORT_DYLIB_PATH)"]
fn onnx_model_removes_noise_and_keeps_the_voice() {
    let noisy = samples(NOISY);
    let clean = samples(CLEAN);
    let mut model = Dpdfnet::new(Model::Dpdfnet2, denoise::DEFAULT_ATTN_LIMIT_DB, None).unwrap();
    let mut out = Vec::with_capacity(noisy.len());
    let (mut frame_in, mut frame_out) = ([0f32; FRAME], [0f32; FRAME]);
    for chunk in noisy.chunks_exact(FRAME) {
        frame_in.copy_from_slice(chunk);
        model.process(&frame_in, &mut frame_out).unwrap();
        out.extend_from_slice(&frame_out);
    }
    let delay = measured_delay(&out, &clean, 24_000);
    println!("DPDFNET_DELAY={delay} stored={}", Model::Dpdfnet2.delay_samples());
    let n = 40_000;
    let aligned = &out[delay..delay + n];
    let reference = &clean[..n];
    let before = snr(&noisy[..n], reference);
    let after = snr(aligned, reference);
    println!("DPDFNET_SNR_BEFORE={before:.2} AFTER={after:.2} CORR={:.4}", correlation(aligned, reference));
    assert!(after > before + 2., "the model must remove noise, before {before:.2} after {after:.2}");
    assert!(correlation(aligned, reference) > 0.9, "the voice must survive: correlation {}", correlation(aligned, reference));
    assert_eq!(delay, Model::Dpdfnet2.delay_samples(), "the stored delay is the measured one");
    assert!(aligned.iter().all(|x| x.is_finite() && x.abs() <= 4.), "output must stay finite and bounded");
}

/// DFN3's delay is stored too, and the path compensates with it, so the number must be the measured one.
#[test]
fn dfn3_delay_is_the_stored_constant() {
    let noisy = samples(NOISY);
    let mut processor = Factory::new().unwrap().fresh();
    let mut out = Vec::with_capacity(noisy.len());
    let (mut frame_in, mut frame_out) = ([0f32; FRAME], [0f32; FRAME]);
    for chunk in noisy.chunks_exact(FRAME) {
        frame_in.copy_from_slice(chunk);
        processor.process(&frame_in, &mut frame_out, false).unwrap();
        out.extend_from_slice(&frame_out);
    }
    let delay = measured_delay(&out, &noisy, 24_000);
    println!("DFN3_DELAY={delay} stored={}", Model::Dfn3.delay_samples());
    assert_eq!(delay, Model::Dfn3.delay_samples(), "DFN3's stored delay is the measured one");
}

/// The model choice is applied at session start and must not change what DFN3 does: the same bytes come
/// out of a DFN3 denoiser whatever model the factory was asked for.
#[test]
fn choosing_another_model_leaves_dfn3_output_alone() {
    let noisy = samples(NOISY);
    let mut a = Factory::new().unwrap().denoiser().unwrap();
    let mut b = Factory::for_model(Model::Dfn3, denoise::MAX_ATTN_LIMIT_DB).unwrap().denoiser().unwrap();
    assert!(matches!(a, Denoiser::Dfn3(_)));
    let (mut x, mut ya, mut yb) = ([0f32; FRAME], [0f32; FRAME], [0f32; FRAME]);
    for chunk in noisy.chunks_exact(FRAME).take(50) {
        x.copy_from_slice(chunk);
        a.process(&x, &mut ya, false).unwrap();
        b.process(&x, &mut yb, false).unwrap();
        assert_eq!(ya.map(f32::to_bits), yb.map(f32::to_bits), "DFN3 output changed with the model setting");
    }
}

/// Real-time factor of each model on the same 1 s of audio, one thread, one process. Run with
/// `--release`: the DFN3 side is Rust and its speed depends on the profile, the ONNX side is the same
/// C++ library either way, so a debug measurement would flatter the wrong model.
#[test]
#[ignore = "measurement: needs ONNX Runtime, run with --release"]
fn rtf_of_each_model_on_the_same_audio() {
    use std::time::Instant;
    let noisy = samples(NOISY);
    let frames: Vec<[f32; FRAME]> = noisy.chunks_exact(FRAME).map(|c| { let mut f = [0f32; FRAME]; f.copy_from_slice(c); f }).collect();
    let audio_seconds = frames.len() as f64 * 0.01;
    let measure = |mut d: Denoiser| -> f64 {
        let mut out = [0f32; FRAME];
        for f in frames.iter().take(10) { d.process(f, &mut out, false).unwrap(); }
        let t = Instant::now();
        for f in &frames { d.process(f, &mut out, false).unwrap(); }
        t.elapsed().as_secs_f64() / audio_seconds
    };
    let dfn3 = measure(Factory::new().unwrap().denoiser().unwrap());
    let dpdfnet2 = measure(Factory::for_model(Model::Dpdfnet2, denoise::DEFAULT_ATTN_LIMIT_DB).unwrap().denoiser().unwrap());
    println!("RTF_DFN3={dfn3:.3} RTF_DPDFNET2={dpdfnet2:.3} RATIO={:.2}", dpdfnet2 / dfn3);
    assert!(dpdfnet2 < 0.9, "the stronger model must still run faster than real time on this machine");
}
