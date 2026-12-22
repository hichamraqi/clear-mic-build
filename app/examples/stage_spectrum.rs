//! Per-stage spectrum of the real chain on one recording: the level at 50, 100, 200 and 300 Hz and the local
//! floor around them, measured at the input, after the pre-model stage (the hum tracker and its notch comb),
//! after the model, and after the post stage.
//! Usage: cargo run --release --example stage_spectrum -- <file.wav> <start_seconds> <seconds>
//! The WAV must be 48 kHz, mono, 16-bit PCM (ffmpeg -ac 1 -ar 48000 -sample_fmt s16).
use clear_mic::quality::{Chain, Quality};
use clear_mic::FRAME;
use std::fs;

fn read_wav_mono(path: &str) -> Result<Vec<f32>, String> {
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("not a RIFF/WAVE file".into());
    }
    let mut pos = 12;
    let (mut channels, mut rate, mut bits) = (1usize, 48000usize, 16usize);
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
        out.push(i16::from_le_bytes([bytes[i], bytes[i + 1]]) as f32 / 32768.);
    }
    Ok(out)
}

/// Goertzel level at one frequency over a window, in dB relative to full scale.
fn band_db(window: &[f32], freq: f64) -> f64 { clear_mic::hum_report::level_db(window, freq) }

/// The floor around the harmonics: the median of the same measurement at 90..810 Hz, step 10 Hz, leaving out
/// the bins that sit on a harmonic of 50 Hz.
fn local_floor(window: &[f32]) -> f64 { clear_mic::hum_report::floor_db(window) }

fn rms_db(w: &[f32]) -> f64 {
    if w.is_empty() { return -120. }
    let ss: f64 = w.iter().map(|v| *v as f64 * *v as f64).sum();
    (10. * (ss / w.len() as f64).max(1e-24).log10()).max(-120.)
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 4 {
        eprintln!("usage: stage_spectrum <file.wav> <start_seconds> <seconds>");
        std::process::exit(2);
    }
    let audio = read_wav_mono(&a[1]).unwrap_or_else(|e| { eprintln!("{e}"); std::process::exit(2) });
    let start = (a[2].parse::<f64>().unwrap_or(0.) * 48000.) as usize;
    let secs = a[3].parse::<f64>().unwrap_or(10.);
    let pre_gain: f32 = 10f32.powf(a.get(5).and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.) / 20.);
    let end = (start + (secs * 48000.) as usize).min(audio.len());
    if start >= end { eprintln!("range outside the file"); std::process::exit(2); }

    // His own settings file, so the chain measured is the chain he runs.
    let q = match a.get(4) {
        Some(p) => {
            let text = fs::read_to_string(p).unwrap_or_else(|e| { eprintln!("settings {p}: {e}"); std::process::exit(2) });
            let st = clear_mic::settings::Settings::parse(&text);
            println!("settings from {p}: model {:?}, dehum {}, hum_filter {}, spectral {}, level_target {}",
                st.quality.model, st.quality.dehum, st.quality.hum_filter, st.quality.spectral, st.quality.level_target);
            st.quality
        }
        None => Quality::default(),
    };
    let mut chain = Chain::new(&q, 0);
    // Optional experiment: this harmonic's depth cap and Q, so one build can try
    // several settings on the same recording.
    if let Some(depth) = a.get(6).and_then(|v| v.parse::<f32>().ok()) {
        let mut p = clear_mic::hum_tracker::HumParams::default();
        let q_h6 = a.get(7).and_then(|v| v.parse::<f32>().ok()).unwrap_or(p.notch_q[5]);
        p.notch_cap_db[5] = depth;
        p.notch_q[5] = q_h6;
        chain.set_hum_params(p);
        println!("experiment: 300 Hz cap {depth} dB, Q {q_h6}");
    }
    let factory = clear_mic::Factory::with(&q).expect("factory");
    let mut model = factory.denoiser().expect("denoiser");

    // The four measurement windows, one per stage.
    let (mut input, mut pre, mut post_model, mut post) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut speech_input = Vec::new();
    let mut speech_pre = Vec::new();

    let mut at = start;
    while at + FRAME <= end {
        let mut frame = [0f32; FRAME];
        frame.copy_from_slice(&audio[at..at + FRAME]);
        let raw_level = rms_db(&frame);
        for v in frame.iter_mut() { *v *= pre_gain; }
        at += FRAME;
        let mut pre_frame = [0f32; FRAME];
        chain.pre(&frame, &mut pre_frame);
        let mut model_frame = [0f32; FRAME];
        model.process(&pre_frame, &mut model_frame, false).expect("model");
        let mut post_frame = [0f32; FRAME];
        chain.post(&pre_frame, &mut model_frame);
        post_frame.copy_from_slice(&model_frame);
        input.extend_from_slice(&frame);
        pre.extend_from_slice(&pre_frame);
        post_model.extend_from_slice(&model_frame);
        post.extend_from_slice(&post_frame);
        // Speech frames are the ones the microphone carries well above the room: this is the voice band guard.
        if raw_level > -50.0 {
            speech_input.extend_from_slice(&frame);
            speech_pre.extend_from_slice(&pre_frame);
        }
    }

    let floor = local_floor(&input);
    println!("file {} range {:.1}s..{:.1}s, {:.1} s analysed", a[1], start as f64 / 48000., end as f64 / 48000., (end - start) as f64 / 48000.);
    println!("pre-gain {:+.1} dB applied before the chain", 20. * pre_gain.log10());
    println!("input RMS {:.1} dBFS, speech frames {:.1} s of it", rms_db(&input), speech_input.len() as f64 / 48000.);
    println!();
    println!("{:<10} {:>10} {:>10} {:>10} {:>10} {:>12}", "stage", "50 Hz", "100 Hz", "200 Hz", "300 Hz", "floor");
    for (name, w) in [("input", &input), ("after pre", &pre), ("after model", &post_model), ("after post", &post)] {
        let f = local_floor(w);
        println!("{:<10} {:>10.1} {:>10.1} {:>10.1} {:>10.1} {:>12.1}", name, band_db(w, 50.), band_db(w, 100.), band_db(w, 200.), band_db(w, 300.), f);
    }
    println!();
    println!("margins above the input floor ({floor:.1} dBFS):");
    for (name, w) in [("input", &input), ("after pre", &pre), ("after model", &post_model), ("after post", &post)] {
        println!("{:<12} 50 Hz {:>6.1}  100 Hz {:>6.1}  200 Hz {:>6.1}  300 Hz {:>6.1}", name,
            band_db(w, 50.) - floor, band_db(w, 100.) - floor, band_db(w, 200.) - floor, band_db(w, 300.) - floor);
    }
    println!();
    // What the detector made of the same frames: the tracker only ever sees
    // speech through this, so a frame it calls hum is a frame the hold cannot use.
    let mut vad = clear_mic::vad::Vad::default();
    let mut vad_speech = 0usize;
    let mut gate_open = 0usize;
    let mut frozen = 0usize;
    let mut max_frozen = 0u32;
    let mut flat: Vec<f32> = Vec::new();
    let mut zcr: Vec<f32> = Vec::new();
    let mut above: Vec<f32> = Vec::new();
    let mut frames = 0usize;
    let mut probe_chain = Chain::new(&q, 0);
    let mut at2 = start;
    while at2 + FRAME <= end {
        let mut f = [0f32; FRAME];
        f.copy_from_slice(&audio[at2..at2 + FRAME]);
        at2 += FRAME;
        for v in f.iter_mut() { *v *= pre_gain; }
        let out = vad.process(&f);
        if out.speech { vad_speech += 1; }
        flat.push(out.flatness);
        zcr.push(out.zcr);
        above.push(out.energy_db - out.floor_db);
        let mut pre2 = [0f32; FRAME];
        probe_chain.pre(&f, &mut pre2);
        let st = probe_chain.hum_state();
        if st.hum_gate_open { gate_open += 1; }
        if st.frozen { frozen += 1; }
        max_frozen = max_frozen.max(st.frozen_ms);
        frames += 1;
    }
    let med = |v: &mut Vec<f32>| { v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal)); if v.is_empty() { f32::NAN } else { v[v.len() / 2] } };
    let p90 = |v: &mut Vec<f32>| { v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal)); if v.is_empty() { f32::NAN } else { v[(v.len() * 9 / 10).min(v.len() - 1)] } };
    println!();
    println!("detector over {frames} frames: speech {:.0}%, tracker gate open (frame hum) {:.0}%, hold on {:.0}%, longest hold {:.1} s",
        100. * vad_speech as f64 / frames.max(1) as f64,
        100. * gate_open as f64 / frames.max(1) as f64,
        100. * frozen as f64 / frames.max(1) as f64,
        max_frozen as f64 / 1000.);
    println!("  energy over floor: median {:+.1} dB, 90th {:+.1} dB; flatness median {:.4} (min 0.005), zcr median {:.4} (min 0.01)",
        med(&mut above), p90(&mut above), med(&mut flat), med(&mut zcr));

    let hs = chain.hum_state();
    println!("comb at the end: f0 {:.2} Hz, {}, hold {} for {:.1} s, frame {}",
        hs.f0_hz, if hs.locked { "locked" } else { "not locked" },
        if hs.frozen { "on" } else { "off" }, hs.frozen_ms as f64 / 1000.,
        if hs.hum_gate_open { "hum" } else { "speech" });
    println!();
    println!("voice band during speech frames: 100-300 Hz region, input vs after pre");
    let region = |w: &[f32]| -> f64 {
        let mut s = 0f64;
        let mut f: f64 = 100.0;
        while f <= 300.0 { let p = 10f64.powf(band_db(w, f) / 10.); s += p; f += 10.0; }
        10. * s.max(1e-24).log10()
    };
    println!("  input {:.1} dB, after pre {:.1} dB, change {:+.1} dB", region(&speech_input), region(&speech_pre), region(&speech_pre) - region(&speech_input));
}
