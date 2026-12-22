//! Measure one recording through the model alone: 50 Hz band energy before and after, in dB.
//! Usage: cargo run --release --example hum_measure -- <file.wav> [start_seconds] [seconds]
//! The WAV must be 48 kHz, mono, 16-bit PCM (ffmpeg -ac 1 -ar 48000 -sample_fmt s16).
use std::fs;

fn read_wav_mono(path: &str) -> Result<Vec<f32>, String> {
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("not a RIFF/WAVE file".into());
    }
    let mut pos = 12;
    let mut channels = 1usize;
    let mut rate = 48000usize;
    let mut bits = 16usize;
    let mut data: Option<(usize, usize)> = None;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let len = u32::from_le_bytes([bytes[pos + 4], bytes[pos + 5], bytes[pos + 6], bytes[pos + 7]]) as usize;
        let body = pos + 8;
        if id == b"fmt " {
            channels = u16::from_le_bytes([bytes[body + 2], bytes[body + 3]]) as usize;
            rate = u32::from_le_bytes([bytes[body + 4], bytes[body + 5], bytes[body + 6], bytes[body + 7]]) as usize;
            bits = u16::from_le_bytes([bytes[body + 14], bytes[body + 15]]) as usize;
        } else if id == b"data" {
            data = Some((body, len.min(bytes.len().saturating_sub(body))));
            break;
        }
        pos = body + len + (len & 1);
    }
    let (start, len) = data.ok_or("no data chunk")?;
    if channels != 1 || rate != 48000 || bits != 16 {
        return Err(format!("need 48 kHz mono 16-bit, got {rate} Hz, {channels} ch, {bits} bit"));
    }
    let mut out = Vec::with_capacity(len / 2);
    for i in (start..start + len - 1).step_by(2) {
        let v = i16::from_le_bytes([bytes[i], bytes[i + 1]]);
        out.push(v as f32 / 32768.);
    }
    Ok(out)
}

fn band_db(window: &[f32], freq: f64) -> f64 {
    if window.is_empty() { return -120. }
    let n = window.len() as f64;
    let coeff = 2. * (2. * std::f64::consts::PI * freq / 48000.).cos();
    let (mut s0, mut s1, mut s2) = (0f64, 0f64, 0f64);
    for v in window { s0 = *v as f64 + coeff * s1 - s2; s2 = s1; s1 = s0; }
    let power = s1 * s1 + s2 * s2 - coeff * s1 * s2;
    (10. * (power / n).max(1e-24).log10()).max(-120.)
}

/// The output must not be a flat line: a chain that returns a constant (silence or a steady tone) is broken even
/// when its level is not zero. Splits the output into one-second blocks and reports the spread.
fn output_spread_db(window: &[f32]) -> (f64, f64) {
    let block = 48_000;
    let mut levels: Vec<f64> = Vec::new();
    for chunk in window.chunks(block) {
        if chunk.len() >= block / 2 {
            levels.push(rms_db(chunk));
        }
    }
    if levels.len() < 2 {
        return (0.0, 0.0);
    }
    let lo = levels.iter().cloned().fold(f64::INFINITY, f64::min);
    let hi = levels.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    (lo, hi)
}

fn rms_db(window: &[f32]) -> f64 {
    if window.is_empty() { return -120. }
    let ss: f64 = window.iter().map(|v| *v as f64 * *v as f64).sum();
    (10. * (ss / window.len() as f64).max(1e-24).log10()).max(-120.)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let path = args.get(1).cloned().unwrap_or_else(|| "/tmp/hum48.wav".into());
    let start_s: f64 = args.get(2).and_then(|v| v.parse().ok()).unwrap_or(120.);
    let seconds: f64 = args.get(3).and_then(|v| v.parse().ok()).unwrap_or(30.);
    let audio = read_wav_mono(&path).expect("wav");
    println!("file {} : {:.1} s of audio", path, audio.len() as f64 / 48000.);
    let begin = ((start_s * 48000.) as usize).min(audio.len().saturating_sub(1));
    let end = (begin + (seconds * 48000.) as usize).min(audio.len());
    let gain: f32 = std::env::var("HUM_GAIN").ok().and_then(|v| v.parse().ok()).unwrap_or(1.0);
    let segment: Vec<f32> = audio[begin..end].iter().map(|v| v * gain).collect();
    let segment = &segment[..];
    let frame = clear_mic::FRAME;
    let frames = segment.len() / frame;
    let mut processor = clear_mic::Factory::new().expect("DFN3").fresh();
    let mut gain_stage = clear_mic::agc::InputGain::new();
    let mut out = [0f32; clear_mic::FRAME];
    let mut processed = Vec::with_capacity(frames * frame);
    let started = std::time::Instant::now();
    let mut lifted = Vec::with_capacity(frames * frame);
    let use_agc = std::env::var("HUM_NO_AGC").is_err();
    for f in 0..frames {
        let mut block = [0f32; clear_mic::FRAME];
        block.copy_from_slice(&segment[f * frame..(f + 1) * frame]);
        let g = if use_agc { gain_stage.step(&block) } else { 1.0 };
        for v in block.iter_mut() { *v = (*v as f64 * g) as f32 }
        lifted.extend_from_slice(&block);
        processor.process(&block, &mut out, false).expect("model");
        // Take the lift back out, so the level that leaves is the level that came in.
        for v in out.iter_mut() { *v = (*v as f64 / g) as f32 }
        processed.extend_from_slice(&out);
    }
    let elapsed = started.elapsed().as_secs_f64();
    // The model answers late, and the segment is long: compare the second half of each, where both are steady.
    let half = frames / 2 * frame;
    let (before, after) = (&segment[half..], &processed[half..]);
    let (b50, a50) = (band_db(before, 50.), band_db(after, 50.));
    let (lo, hi) = output_spread_db(after);
    println!(
        "Output is not flat: quietest second {:.1} dBFS, loudest second {:.1} dBFS, spread {:.1} dB ({}).",
        lo,
        hi,
        hi - lo,
        if hi - lo > 1.0 { "varies" } else { "FLAT - chain returns a constant" }
    );
    println!(
        "MODEL {}: 50 Hz band {:.1} dBFS before, {:.1} dBFS after, cut {:.1} dB. Overall RMS in {:.1} dBFS, out {:.1} dBFS. Input gain {:+.1} dB (mic {:.1} dBFS -> {:.1} dBFS). Processed {} frames in {:.1} s.",
        if use_agc { "WITH INPUT GAIN" } else { "ALONE" },
        b50, a50, a50 - b50, rms_db(&segment[half..]), rms_db(after), gain_stage.db(), gain_stage.input_dbfs(), gain_stage.input_dbfs() + gain_stage.db(), frames, elapsed
    );
}
