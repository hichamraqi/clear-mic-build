//! The acceptance measurement: one recording through the real chain with one model, and the six
//! numbers the model is judged on.
//! Usage: acceptance <in.wav> <out.wav> <model-key> [hp_hz]
//! Method, fixed so two people measure the same thing:
//!   floor  = median of the 90-810 Hz band on the six quietest 50 ms frames
//!   margin = peak within 8 Hz of each harmonic, over that same floor
//!   high band = energy 4-12 kHz over 300-3400 Hz on the twelve loudest frames
use clear_mic::denoise::Model;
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

fn write_wav_mono(path: &str, samples: &[f32]) -> Result<(), String> {
    // 32-bit float, not 16: a 16-bit file cannot hold anything below about -96 dBFS, and the
    // whole point of the measurement is the noise floor the model leaves behind.
    let mut out = Vec::with_capacity(samples.len() * 4);
    for v in samples {
        out.extend_from_slice(&v.to_le_bytes());
    }
    let mut w = Vec::with_capacity(44 + out.len());
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&((36 + out.len()) as u32).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&3u16.to_le_bytes()); // IEEE float
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&48_000u32.to_le_bytes());
    w.extend_from_slice(&(48_000u32 * 4).to_le_bytes());
    w.extend_from_slice(&4u16.to_le_bytes());
    w.extend_from_slice(&32u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&(out.len() as u32).to_le_bytes());
    w.extend_from_slice(&out);
    fs::write(path, w).map_err(|e| e.to_string())
}

/// Level at one frequency over a window, in dB. A Goertzel at the exact frequency: the
/// harmonics of 50 Hz do not land on FFT bin centres at 48 kHz, and a bin reading would
/// be a decibel or two off depending on where the window puts them.
fn level_db(window: &[f32], hz: f64) -> f64 {
    if window.is_empty() {
        return -200.0;
    }
    let n = window.len() as f64;
    let coeff = 2.0 * (2.0 * std::f64::consts::PI * hz / 48_000.0).cos();
    let (mut s0, mut s1, mut s2) = (0f64, 0f64, 0f64);
    for v in window {
        s0 = *v as f64 + coeff * s1 - s2;
        s2 = s1;
        s1 = s0;
    }
    let power = (s1 * s1 + s2 * s2 - coeff * s1 * s2).max(0.0);
    let amp = 2.0 * power.sqrt() / n;
    (20.0 * amp.max(1e-12).log10()).max(-200.0)
}

/// The local floor: the median level of 90..810 Hz in 10 Hz steps.
fn floor_db(window: &[f32]) -> f64 {
    let mut v: Vec<f64> = Vec::new();
    let mut f = 90.0;
    while f <= 810.0 {
        v.push(level_db(window, f));
        f += 10.0;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

/// The peak level within 8 Hz of `hz`, over that same floor.
fn margin_db(window: &[f32], hz: f64, floor: f64) -> f64 {
    let mut peak = -200f64;
    let mut f = hz - 8.0;
    while f <= hz + 8.0 {
        peak = peak.max(level_db(window, f));
        f += 1.0;
    }
    peak - floor
}

/// Energy in a band, summed from 10 Hz probes.
fn band_energy(window: &[f32], lo: f64, hi: f64) -> f64 {
    let mut sum = 0f64;
    let mut f = lo;
    while f <= hi {
        let l = level_db(window, f);
        sum += 10f64.powf(l / 10.0);
        f += 10.0;
    }
    10.0 * sum.max(1e-24).log10()
}

fn report(name: &str, audio: &[f32]) {
    let block = 2400usize; // 50 ms
    let mut frames: Vec<(f64, usize)> = Vec::new();
    let mut at = 0usize;
    while at + block <= audio.len() {
        let w = &audio[at..at + block];
        let rms: f64 = (w.iter().map(|v| (*v as f64) * (*v as f64)).sum::<f64>() / w.len() as f64).sqrt();
        frames.push((rms, at));
        at += block;
    }
    // Digital silence is not a quiet frame: a clipped-out gap would set the floor at -200
    // and every margin would read zero. Only frames that carry something are ranked.
    let live: Vec<(f64, usize)> = frames.iter().copied().filter(|f| f.0 > 10f64.powf(-85.0 / 20.0)).collect();
    let mut frames = if live.len() >= 18 { live } else { frames };
    frames.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    let quiet: Vec<usize> = frames.iter().take(6).map(|f| f.1).collect();
    let loud: Vec<usize> = frames.iter().rev().take(12).map(|f| f.1).collect();

    // 200 ms for the measurement, not 50: a 50 ms window cannot resolve a 50 Hz line from
    // its neighbours, and the fundamental is the one harmonic a hum must get right.
    let measure = 9_600usize;
    let mut margins = [0f64; 4];
    let mut floors: Vec<f64> = Vec::new();
    for start in &quiet {
        let end = (*start + measure).min(audio.len());
        let w = &audio[*start..end];
        let floor = floor_db(w);
        floors.push(floor);
        for (i, hz) in [50.0, 100.0, 200.0, 300.0].iter().enumerate() {
            margins[i] += margin_db(w, *hz, floor) / quiet.len() as f64;
        }
    }
    floors.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let floor = floors[floors.len() / 2];
    let mut high = 0f64;
    for start in &loud {
        let end = (*start + measure).min(audio.len());
        let w = &audio[*start..end];
        high += (band_energy(w, 4_000.0, 12_000.0) - band_energy(w, 300.0, 3_400.0)) / loud.len() as f64;
    }
    println!(
        "{name:<22} floor {floor:7.1} dBFS   margins {:6.1} {:6.1} {:6.1} {:6.1} dB   high band {high:6.1} dB",
        margins[0], margins[1], margins[2], margins[3]
    );
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 4 {
        eprintln!("usage: acceptance <in.wav> <out.wav> <model-key> [hp_hz]");
        std::process::exit(2);
    }
    let input = read_wav_mono(&a[1]).unwrap_or_else(|e| { eprintln!("{e}"); std::process::exit(2) });
    let model = Model::parse(&a[3]).unwrap_or_else(|| { eprintln!("unknown model key {}", a[3]); std::process::exit(2) });
    let hp: u32 = a.get(4).and_then(|v| v.parse().ok()).unwrap_or(0);
    let dehum: bool = a.get(5).map(|v| v != "0").unwrap_or(true);
    // "model" runs the model and nothing else: the offline comparison is against the model,
    // so a chain stage in the middle would make the two numbers incomparable.
    let model_only: bool = a.get(6).map(|v| v == "model").unwrap_or(false);
    // The app lifts a quiet microphone to the level the model works at and takes the same gain
    // back out afterwards. Zero here measures the model at the microphone's own level.
    let lift_db: f64 = a.get(7).and_then(|v| v.parse().ok()).unwrap_or(0.0);
    let lift = 10f64.powf(lift_db / 20.0) as f32;

    let mut q = Quality::default();
    q.model = clear_mic::quality::Model::DeepFilterNet3;
    q.dehum = dehum;
    q.hum_filter = false;
    q.spectral = false;
    // The defaults the owner asked for: nothing that measurably hurt him is on.
    q.comfort_noise = false;
    q.level_target = false;
    q.presence_eq = false;
    q.dry_wet = false;
    q.post_filter = 0;
    let mut chain = Chain::new(&q, model.delay_samples());
    let factory = clear_mic::Factory::for_model(model, 0).expect("factory");
    let mut denoiser = factory.denoiser().expect("model");

    // A 4th-order Butterworth high-pass at `hp`, as two cascaded 2nd-order sections, applied after
    // the model the way the chain will apply it.
    let mut hp_stages: Vec<clear_mic::hum_tracker::Biquad> = Vec::new();
    if hp > 0 {
        for q_sec in [0.5412f32, 1.3066] {
            hp_stages.push(clear_mic::hum_tracker::Biquad::high_pass(hp as f32, q_sec, 48_000.0));
        }
    }

    let mut out = Vec::with_capacity(input.len());
    let mut at = 0usize;
    while at + FRAME <= input.len() {
        let mut frame = [0f32; FRAME];
        frame.copy_from_slice(&input[at..at + FRAME]);
        at += FRAME;
        if lift != 1.0 { for v in frame.iter_mut() { *v *= lift; } }
        let mut pre = [0f32; FRAME];
        if model_only { pre.copy_from_slice(&frame); } else { chain.pre(&frame, &mut pre); }
        let mut wet = [0f32; FRAME];
        denoiser.process(&pre, &mut wet, false).expect("model frame");
        let mut post = [0f32; FRAME];
        if model_only { post.copy_from_slice(&wet); } else { chain.post(&pre, &mut wet); post.copy_from_slice(&wet); }
        for b in hp_stages.iter_mut() {
            for v in post.iter_mut() {
                *v = b.process(*v);
            }
        }
        if lift != 1.0 { for v in post.iter_mut() { *v /= lift; } }
        out.extend_from_slice(&post);
    }
    write_wav_mono(&a[2], &out).unwrap_or_else(|e| { eprintln!("{e}"); std::process::exit(2) });

    println!("model {} ({}), high-pass {} Hz, de-hum {}, {}, lift {:+.1} dB, {} samples", model.label(), model.key(), hp, if dehum { "on" } else { "off" }, if model_only { "model only" } else { "full chain" }, lift_db, out.len());
    report("input (raw)", &input);
    report(model.key(), &out);
}
