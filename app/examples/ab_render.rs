//! Render one recording through the shipped chain, for an A/B the owner can judge by ear.
//! Usage: ab_render <in.wav> <out.wav> <raw|dfn3|gentle|nodehum> [settings.txt]
//! 48 kHz mono 16-bit in and out. No gain staging and no normalisation here: every
//! sample is rendered at unity so the four files differ only in the processing
//! under test, and the caller normalises them to the same RMS afterwards.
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
    let mut out = Vec::with_capacity(samples.len() * 2);
    for v in samples {
        let s = (v.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        out.extend_from_slice(&s.to_le_bytes());
    }
    let mut w = Vec::with_capacity(44 + out.len());
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&((36 + out.len()) as u32).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&48_000u32.to_le_bytes());
    w.extend_from_slice(&96_000u32.to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&(out.len() as u32).to_le_bytes());
    w.extend_from_slice(&out);
    fs::write(path, w).map_err(|e| e.to_string())
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 4 {
        eprintln!("usage: ab_render <in.wav> <out.wav> <raw|dfn3|gentle|nodehum> [settings.txt]");
        std::process::exit(2);
    }
    let mode = a[3].as_str();
    let audio = read_wav_mono(&a[1]).unwrap_or_else(|e| { eprintln!("{e}"); std::process::exit(2) });

    if mode == "raw" {
        write_wav_mono(&a[2], &audio).unwrap_or_else(|e| { eprintln!("{e}"); std::process::exit(2) });
        println!("{mode}: {} samples copied unprocessed", audio.len());
        return;
    }

    let text = match a.get(4) {
        Some(p) => fs::read_to_string(p).unwrap_or_else(|e| { eprintln!("settings {p}: {e}"); std::process::exit(2) }),
        None => String::new(),
    };
    let mut q: Quality = if text.is_empty() { Quality::default() } else { clear_mic::settings::Settings::parse(&text).quality };
    q.model = clear_mic::quality::Model::DeepFilterNet3;
    let attn = match mode {
        // The shipped build's attenuation for DFN3 is the factory default, and the
        // settings key only reaches the ONNX models. This renders what the setting
        // would sound like if it did reach DFN3.
        "gentle" => 8.0,
        _ => 12.0,
    };
    if mode == "nodehum" {
        q.dehum = false;
    }
    println!("{mode}: model {:?}, dehum {}, hum_filter {}, spectral {}, attn {} dB",
        q.model, q.dehum, q.hum_filter, q.spectral, attn);

    let factory = clear_mic::Factory::with(&q).expect("factory");
    let mut model = factory.denoiser().expect("denoiser");
    model.set_atten_lim(attn);
    let mut chain = Chain::new(&q, model.lookahead_frames());
    let mut out = Vec::with_capacity(audio.len());
    let mut at = 0usize;
    while at + FRAME <= audio.len() {
        let mut frame = [0f32; FRAME];
        frame.copy_from_slice(&audio[at..at + FRAME]);
        at += FRAME;
        let mut pre = [0f32; FRAME];
        chain.pre(&frame, &mut pre);
        let mut wet = [0f32; FRAME];
        model.process(&pre, &mut wet, false).expect("model");
        let mut post = [0f32; FRAME];
        chain.post(&pre, &mut wet);
        post.copy_from_slice(&wet);
        out.extend_from_slice(&post);
    }
    write_wav_mono(&a[2], &out).unwrap_or_else(|e| { eprintln!("{e}"); std::process::exit(2) });
    println!("{mode}: {} samples out", out.len());
}
