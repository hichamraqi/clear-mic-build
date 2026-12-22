//! ONNX voice engine: RVC v2 40k behind three fixed-shape graphs (E1 prototype).
//!
//! Pipeline per `convert` call (mirrors voice/engine/onnx_adapter.py exactly):
//!   16 kHz mono chunk in -> rolling window -> ContentVec features
//!   -> F0 (FCPE when the asset dir carries fcpe.onnx, else RMVPE with its
//!   HTK mel front end computed here) -> NSF generator at 40 kHz
//!   -> newest NEW_FRAMES kept -> linear resample to 16 kHz.
//! No retrieval index: the 176 MB speaker.index is never read (index_rate = 0).
//!
//! Prototype gaps, same as the Python adapter: no SOLA/crossfade between
//! chunks, linear resampler, full-window recompute every call.

use ndarray::{Array2, Array3};
use ort::session::Session;

/// Every inference session goes through this builder. Defaults are tuned for a realtime
/// laptop, not throughput: at most RVC_ORT_THREADS intra-op threads (default 2, so the audio
/// engine, the denoiser and the rest of the machine keep cores), sequential execution, and
/// thread-pool spinning OFF - ORT's default spinning burns every physical core between
/// chunks and starved the audio driver path (R-10 on i5-10210U, Dec 2026).
fn session_builder() -> Result<ort::session::builder::SessionBuilder, ort::Error> {
    let n = std::env::var("RVC_ORT_THREADS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|&n| (1..=8).contains(&n))
        .unwrap_or(2);
    Session::builder()?
        .with_intra_threads(n)?
        .with_inter_threads(1)?
        .with_config_entry("session.intra_op.allow_spinning", "0")?
        .with_config_entry("session.inter_op.allow_spinning", "0")
}
use rustfft::{num_complex::Complex32, Fft};
use std::sync::Arc;

pub const SR_IN: usize = 16000;
pub const SR_OUT: usize = 40000;
/// Default streaming window: 560 ms (8960 samples @16k). The w360 variant is
/// 5760. The loaded graphs fix the real geometry; these are the defaults.
pub const WINDOW: usize = 8960;
pub const NEW_FRAMES: usize = 16;
/// Overlap frames re-rendered per call for the join crossfade (40 ms).
pub const XF_FRAMES: usize = 4;
pub const N_FFT: usize = 1024;
pub const HOP: usize = 160;
pub const N_MEL: usize = 128;

const F0_MEL_MIN: f32 = 77.755; // 1127 * ln(1 + 50/700)
const F0_MEL_MAX: f32 = 1064.4086; // 1127 * ln(1 + 1100/700)

/// Streaming geometry derived from the window size (samples @16k).
/// Frames run at 100 Hz (hop 160); the generator emits 400 samples per frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Geometry {
    pub window: usize,
    pub p_len: usize,
    pub new_frames: usize,
    /// Overlap frames rendered before the new chunk each call, crossfaded
    /// with the previous render's tail. Kills the join clicks the raw
    /// prototype had (every call restarts the NSF excitation otherwise).
    pub xf_frames: usize,
    pub flow_head: usize,
}

impl Geometry {
    pub fn for_window(window: usize) -> Self {
        let p_len = window / HOP;
        Geometry {
            window,
            p_len,
            new_frames: NEW_FRAMES,
            xf_frames: XF_FRAMES,
            // Upstream rule (models.py infer): flow noise stops 24 frames
            // before the emitted chunk.
            flow_head: (p_len - NEW_FRAMES).saturating_sub(24),
        }
    }
    /// Frames the net_g graph returns per call: the new chunk plus overlap.
    pub fn ret_frames(&self) -> usize {
        self.new_frames + self.xf_frames
    }
    /// Samples @40k the graph returns per call.
    pub fn out40(&self) -> usize {
        self.ret_frames() * (SR_OUT / 100)
    }
    /// Overlap length at the engine rate (16k).
    pub fn xf16(&self) -> usize {
        self.xf_frames * (SR_OUT / 100) * SR_IN / SR_OUT
    }
    /// Samples @16k emitted per call.
    pub fn emit16(&self) -> usize {
        self.new_frames * (SR_OUT / 100) * SR_IN / SR_OUT
    }
}

/// Raised-cosine fade-in ramp of `n` samples (0 -> 1), for chunk joins.
pub fn fade_in_ramp(n: usize) -> Vec<f32> {
    (0..n)
        .map(|i| 0.5 - 0.5 * (std::f32::consts::PI * (i as f32 + 0.5) / n as f32).cos())
        .collect()
}

/// Mix the overlap region of two renders of the same time span: starts as
/// `prev_tail`, ends as `cur`. Pure so the continuity tests can drive it.
pub fn crossfade(prev_tail: &[f32], cur: &[f32], fade_in: &[f32]) -> Vec<f32> {
    cur.iter()
        .zip(prev_tail.iter().zip(fade_in.iter()))
        .map(|(&c, (&p, &f))| c * f + p * (1.0 - f))
        .collect()
}

/// A selectable engine profile: window size + contentvec variant.
/// Model id grammar: `rvc-v2-40k-onnx-w{ms}` or `rvc-v2-40k-onnx-w{ms}-{variant}`.
/// `rvc-v2-40k-onnx-w560` is the quality profile (fp32 graphs);
/// `rvc-v2-40k-onnx-w360-int8pc` is the fast profile (int8 per-channel
/// contentvec, fp32 net_g). the author picks between them in the app.
#[derive(Debug, Clone, PartialEq)]
pub struct Profile {
    pub window: usize,
    pub variant: String,
}

pub fn parse_profile(model_id: &str) -> Option<Profile> {
    let pos = model_id.rfind("-w")?;
    let rest = model_id.get(pos + 2..)?;
    let digits: usize = rest.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    let ms: usize = rest.get(..digits)?.parse().ok()?;
    let variant = match rest.get(digits..)? {
        "" => "fp32",
        v if v.starts_with('-') => v.get(1..)?,
        _ => return None,
    };
    if variant.is_empty() {
        return None;
    }
    Some(Profile {
        window: ms * SR_IN / 1000,
        variant: variant.to_string(),
    })
}

/// Model ids look like `rvc-v2-40k-onnx-w560`; the suffix is the window in ms.
pub fn window_samples_from_model_id(model_id: &str) -> Option<usize> {
    parse_profile(model_id).map(|p| p.window)
}

/// Shared contentvec graph for a profile, following the exporter's naming:
/// `contentvec[_w{ms}][_{variant}].onnx`, no _w tag on the 8960 default,
/// no variant tag on fp32.
pub fn contentvec_filename(p: &Profile) -> String {
    let wtag = if p.window == WINDOW {
        String::new()
    } else {
        format!("_w{}", p.window * 1000 / SR_IN)
    };
    let vtag = if p.variant == "fp32" {
        String::new()
    } else {
        format!("_{}", p.variant)
    };
    format!("contentvec{wtag}{vtag}.onnx")
}

/// RMVPE cents table: 360 bins at 20 cents from 1997.38, padded 4 on each side.
pub fn cents_mapping() -> Vec<f32> {
    let core: Vec<f32> = (0..360)
        .map(|i| 20.0 * i as f32 + 1997.3794)
        .collect();
    let mut padded = vec![0.0f32; 4];
    padded.extend_from_slice(&core);
    padded.extend_from_slice(&[0.0f32; 4]);
    padded
}

/// FCPE cents table: 360 bins evenly spaced in cents between 32.7 and
/// 1975.5 Hz (torchfcpe's grid, matching the Scicom-intl fcpe.onnx export).
pub fn fcpe_cents() -> Vec<f32> {
    let lo = 1200.0 * (32.7f32 / 10.0).log2();
    let hi = 1200.0 * (1975.5f32 / 10.0).log2();
    (0..360).map(|i| lo + (hi - lo) * i as f32 / 359.0).collect()
}

/// Voicing threshold on the FCPE peak salience: torchfcpe's inference
/// default (RMVPE's RVC path uses 0.03 the same way).
pub const FCPE_VOICING_THRESHOLD: f32 = 0.006;

/// FCPE decode for one frame: salience-weighted mean of the 9 bins around
/// the peak, indices clipped at the edges and negative salience dropped
/// (torchfcpe's decoder, as shipped in the export's fcpe_decode.py).
/// Returns Hz, 0.0 when the peak does not clear `threshold`.
pub fn fcpe_decode_frame(sal: &[f32], cents: &[f32], threshold: f32) -> f32 {
    let (mut bi, mut bv) = (0usize, f32::NEG_INFINITY);
    for (j, &v) in sal.iter().enumerate() {
        if v > bv {
            bv = v;
            bi = j;
        }
    }
    if bv <= threshold {
        return 0.0;
    }
    let k = sal.len() as i64;
    let mut num = 0.0f32;
    let mut den = 0.0f32;
    for d in -4i64..=4 {
        let idx = (bi as i64 + d).clamp(0, k - 1) as usize;
        let w = sal[idx].max(0.0);
        num += w * cents[idx];
        den += w;
    }
    if den <= 0.0 {
        return 0.0;
    }
    10.0 * 2f32.powf((num / den) / 1200.0)
}

/// RVC coarse pitch: Hz -> 1..=255 mel-index (rtrvc.get_f0_post).
pub fn f0_to_coarse(hz: f32) -> i64 {
    let mut m = 1127.0 * (1.0 + hz / 700.0).ln();
    if m > 0.0 {
        m = (m - F0_MEL_MIN) * 254.0 / (F0_MEL_MAX - F0_MEL_MIN) + 1.0;
    }
    m.clamp(1.0, 255.0).round() as i64
}

/// Fill unvoiced (0 Hz) frames by linear interpolation between voiced
/// neighbors, nearest voiced value at the edges (rtrvc.get_f0_rmvpe).
pub fn fill_unvoiced(f0: &[f32]) -> Vec<f32> {
    if !f0.iter().any(|&v| v != 0.0) {
        return f0.to_vec();
    }
    let voiced: Vec<usize> = (0..f0.len()).filter(|&i| f0[i] != 0.0).collect();
    let mut out = f0.to_vec();
    for i in 0..f0.len() {
        if f0[i] != 0.0 {
            continue;
        }
        let lo = voiced.iter().rev().find(|&&j| j < i);
        let hi = voiced.iter().find(|&&j| j > i);
        out[i] = match (lo, hi) {
            (Some(&a), Some(&b)) => f0[a] + (f0[b] - f0[a]) * (i - a) as f32 / (b - a) as f32,
            (Some(&a), None) => f0[a],
            (None, Some(&b)) => f0[b],
            _ => 0.0,
        };
    }
    out
}

/// Linear resample of `src` to exactly `want` samples (prototype-grade; the app
/// already has rubato for a proper resampler).
pub fn resample_linear(src: &[f32], want: usize) -> Vec<f32> {
    if src.is_empty() || want == 0 {
        return Vec::new();
    }
    (0..want)
        .map(|i| {
            let pos = i as f32 * (src.len() - 1) as f32 / (want - 1).max(1) as f32;
            let j = (pos.floor() as usize).min(src.len() - 1);
            let frac = pos - j as f32;
            let a = src[j];
            let b = src[(j + 1).min(src.len() - 1)];
            a + (b - a) * frac
        })
        .collect()
}

fn hann_periodic(n: usize) -> Vec<f32> {
    (0..n)
        .map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / n as f32).cos())
        .collect()
}

/// Parse a little `.npy` v1 buffer (f32, C order), as written by
/// export_rvc_onnx.py.
fn read_npy_f32_bytes(b: &[u8]) -> Result<(Vec<usize>, Vec<f32>), String> {
    if b.len() < 10 || &b[0..6] != b"\x93NUMPY" {
        return Err("not an npy file".into());
    }
    let hlen = u16::from_le_bytes([b[8], b[9]]) as usize;
    let header = std::str::from_utf8(&b[10..10 + hlen]).map_err(|_| "npy header not utf8")?;
    if !header.contains("'float32'") && !header.contains("<f4") {
        return Err("npy must be float32".into());
    }
    let shape_start = header.find("'shape'").ok_or("npy shape missing")?;
    let paren = header[shape_start..].find('(').ok_or("npy shape missing")? + shape_start;
    let close = header[paren..].find(')').ok_or("npy shape missing")? + paren;
    let shape: Vec<usize> = header[paren + 1..close]
        .split(',')
        .filter_map(|s| s.trim().parse().ok())
        .collect();
    let n: usize = shape.iter().product();
    let data_off = 10 + hlen;
    if b.len() < data_off + n * 4 {
        return Err("npy data truncated".into());
    }
    let mut out = Vec::with_capacity(n);
    let (chunks, _) = b[data_off..data_off + n * 4].as_chunks::<4>();
    for c in chunks {
        out.push(f32::from_le_bytes(*c));
    }
    Ok((shape, out))
}

/// Pitch tracker the engine runs. FCPE (a single 47.8 MB fp32 graph taking
/// raw audio, MIT licence) is preferred when `fcpe.onnx` sits in the asset
/// dir; otherwise the original RMVPE graph plus its mel front end. Both
/// decode 100 Hz f0 as a salience-weighted mean of 9 bins around the peak.
/// Measured on our test clip (2-core sandbox): median voiced cent error vs
/// RMVPE 5.0 cents, voicing agreement 88.6%, 15.0 vs 56.2 ms per 560 ms
/// window.
pub enum Pitch {
    Rmvpe { session: Session, mel_basis: Array2<f32>, cents: Vec<f32> },
    Fcpe { session: Session, cents: Vec<f32> },
}

/// Build the RMVPE tracker from a session plus the mel basis `.npy`
/// (shape [128, 513], as written by export_rvc_onnx.py).
fn rmvpe_pitch(session: Session, mel_npy: &[u8]) -> Result<Pitch, String> {
    let (shape, basis) = read_npy_f32_bytes(mel_npy)?;
    if shape != [N_MEL, N_FFT / 2 + 1] {
        return Err(format!("mel basis shape {shape:?}"));
    }
    let mel_basis =
        Array2::from_shape_vec((N_MEL, N_FFT / 2 + 1), basis).map_err(|e| e.to_string())?;
    Ok(Pitch::Rmvpe { session, mel_basis, cents: cents_mapping() })
}

pub struct Engine {
    cv: Session,
    pitch: Pitch,
    netg: Session,
    geo: Geometry,
    hann: Vec<f32>,
    fft: Arc<dyn Fft<f32>>,
    ring: Vec<f32>,
    tail: Vec<f32>,    // previous render's overlap region, for the join crossfade
    fade_in: Vec<f32>, // raised-cosine ramp, same length
}

impl Engine {
    /// `dir` holds contentvec.onnx (+ .onnx.data), rmvpe.onnx, netg.onnx and
    /// rmvpe_mel_basis.npy, all produced by export_rvc_onnx.py, and all for the
    /// SAME window (file names carry the _wNNN tag on non-default windows).
    pub fn load(dir: &str) -> Result<Self, String> {
        let netg = std::fs::read(format!("{dir}/netg.onnx")).map_err(|e| format!("netg.onnx: {e}"))?;
        Self::load_profile(
            dir,
            &Profile {
                window: WINDOW,
                variant: "fp32".into(),
            },
            &netg,
        )
    }

    /// Same as `load` but every graph arrives as bytes, so the caller decides
    /// where they live (asset dir, or a verified pack folder via its reader).
    /// Note: graphs with external data (`contentvec.onnx.data`) are not
    /// supported on the bytes path; use `load_profile` for those.
    pub fn load_from_bytes(
        cv: &[u8],
        rmvpe: &[u8],
        netg: &[u8],
        mel_npy: &[u8],
        geo: Geometry,
    ) -> Result<Self, String> {
        let cv = session_builder()
            .and_then(|b| b.commit_from_memory(cv))
            .map_err(|e| format!("contentvec: {e}"))?;
        let rmvpe = session_builder()
            .and_then(|b| b.commit_from_memory(rmvpe))
            .map_err(|e| format!("rmvpe: {e}"))?;
        let netg = session_builder()
            .and_then(|b| b.commit_from_memory(netg))
            .map_err(|e| format!("netg: {e}"))?;
        let pitch = rmvpe_pitch(rmvpe, mel_npy)?;
        Self::from_sessions(cv, pitch, netg, geo)
    }

    /// Load one profile from an asset dir. Shared graphs (contentvec, pitch
    /// tracker) load from FILE so external-data exports (`contentvec.onnx.data`)
    /// work; only the per-voice net_g arrives as bytes, from the verified pack.
    /// The pitch tracker is FCPE when `fcpe.onnx` is present in the dir,
    /// else RMVPE (`rmvpe.onnx` + `rmvpe_mel_basis.npy`).
    pub fn load_profile(
        asset_dir: &str,
        profile: &Profile,
        netg: &[u8],
    ) -> Result<Self, String> {
        let file_session = |name: &str, label: &str| {
            session_builder()
                .and_then(|b| b.commit_from_file(format!("{asset_dir}/{name}")))
                .map_err(|e| format!("{label} ({name}): {e}"))
        };
        let cv = file_session(&contentvec_filename(profile), "contentvec")?;
        let fcpe_path = format!("{asset_dir}/fcpe.onnx");
        let pitch = if std::path::Path::new(&fcpe_path).exists() {
            let session = session_builder()
                .and_then(|b| b.commit_from_file(&fcpe_path))
                .map_err(|e| format!("fcpe (fcpe.onnx): {e}"))?;
            Pitch::Fcpe { session, cents: fcpe_cents() }
        } else {
            let rmvpe = file_session("rmvpe.onnx", "rmvpe")?;
            let mel = std::fs::read(format!("{asset_dir}/rmvpe_mel_basis.npy"))
                .map_err(|e| format!("rmvpe_mel_basis.npy: {e}"))?;
            rmvpe_pitch(rmvpe, &mel)?
        };
        let netg = session_builder()
            .and_then(|b| b.commit_from_memory(netg))
            .map_err(|e| format!("netg: {e}"))?;
        Self::from_sessions(cv, pitch, netg, Geometry::for_window(profile.window))
    }

    /// Common constructor behind every load path.
    pub fn from_sessions(
        cv: Session,
        pitch: Pitch,
        netg: Session,
        geo: Geometry,
    ) -> Result<Self, String> {
        Ok(Self {
            cv,
            pitch,
            netg,
            geo,
            hann: hann_periodic(N_FFT),
            fft: rustfft::FftPlanner::new().plan_fft_forward(N_FFT),
            ring: vec![0.0; geo.window],
            tail: vec![0.0; geo.xf16()],
            fade_in: fade_in_ramp(geo.xf16()),
        })
    }

    /// Which pitch tracker loaded ("fcpe" or "rmvpe"), for logs and benches.
    pub fn pitch_name(&self) -> &'static str {
        match &self.pitch {
            Pitch::Rmvpe { .. } => "rmvpe",
            Pitch::Fcpe { .. } => "fcpe",
        }
    }

    pub fn geometry(&self) -> Geometry {
        self.geo
    }

    /// Log-mel [128, T] for the window: reflect pad 512, periodic hann 1024,
    /// |rfft|, HTK mel basis, log clamp 1e-5. Same recipe as infer/rmvpe.py.
    /// Static so the f0 dispatch can borrow the tracker session mutably.
    fn mel(hann: &[f32], fft: &Arc<dyn Fft<f32>>, basis: &Array2<f32>, audio: &[f32]) -> Array2<f32> {
        let nfft2 = N_FFT / 2;
        let mut x = Vec::with_capacity(audio.len() + N_FFT);
        for i in (1..=nfft2).rev() {
            x.push(audio[i]);
        }
        x.extend_from_slice(audio);
        for i in 0..nfft2 {
            x.push(audio[audio.len() - 2 - i]);
        }
        let frames = 1 + (x.len() - N_FFT) / HOP;
        let mut mag = Array2::<f32>::zeros((N_FFT / 2 + 1, frames));
        let mut buf: Vec<Complex32> = vec![Complex32::default(); N_FFT];
        let mut spec: Vec<Complex32> = vec![Complex32::default(); N_FFT];
        for f in 0..frames {
            let off = f * HOP;
            for i in 0..N_FFT {
                buf[i] = Complex32::new(x[off + i] * hann[i], 0.0);
            }
            spec.copy_from_slice(&buf);
            fft.process(&mut spec);
            for k in 0..=N_FFT / 2 {
                mag[(k, f)] = spec[k].norm();
            }
        }
        let mel = basis.dot(&mag);
        mel.mapv(|v| v.max(1e-5).ln())
    }

    /// Pitch for the window through whichever tracker loaded. RMVPE returns
    /// one value per mel frame (window/HOP + 1 including the center-pad edge
    /// frame, dropped by the caller); FCPE returns window/HOP frames (no pad
    /// frame). Local-average cents decode in both cases.
    fn f0(&mut self, audio: &[f32]) -> Result<Vec<f32>, String> {
        let Self { pitch, hann, fft, .. } = self;
        match pitch {
            Pitch::Rmvpe { session, mel_basis, cents } => {
                let mel = Self::mel(hann, fft, mel_basis, audio);
                let n = mel.shape()[1];
                let pad = n.div_ceil(32) * 32 - n;
                let mut inp = Array3::<f32>::zeros((1, N_MEL, n + pad));
                inp.slice_mut(ndarray::s![0, .., ..n]).assign(&mel);
                let tensor = ort::value::Tensor::from_array(inp).map_err(|e| e.to_string())?;
                let outs = session
                    .run(ort::inputs!["mel" => tensor])
                    .map_err(|e| e.to_string())?;
                let (shape, hidden) = outs["salience"]
                    .try_extract_tensor::<f32>()
                    .map_err(|e| e.to_string())?;
                let t = shape[1] as usize;
                let mut f0 = Vec::with_capacity(n.min(t));
                for i in 0..n.min(t) {
                    let row = &hidden[i * 360..(i + 1) * 360];
                    let (mut bi, mut bv) = (0usize, f32::NEG_INFINITY);
                    for (j, &v) in row.iter().enumerate() {
                        if v > bv {
                            bv = v;
                            bi = j;
                        }
                    }
                    let c = bi + 4;
                    let mut num = 0.0f32;
                    let mut den = 0.0f32;
                    for k in 0..9usize {
                        let s = if c + k >= 4 && c + k - 4 < 360 {
                            row[c + k - 4]
                        } else {
                            0.0
                        };
                        num += s * cents[c + k - 4];
                        den += s;
                    }
                    let mut cents_v = if den > 0.0 { num / den } else { 0.0 };
                    if bv <= 0.03 {
                        cents_v = 0.0;
                    }
                    let mut hz = 10.0 * 2f32.powf(cents_v / 1200.0);
                    if hz == 10.0 {
                        hz = 0.0;
                    }
                    f0.push(hz);
                }
                Ok(f0)
            }
            Pitch::Fcpe { session, cents } => {
                let tensor = ort::value::Tensor::from_array((vec![1usize, audio.len()], audio.to_vec()))
                    .map_err(|e| e.to_string())?;
                let outs = session
                    .run(ort::inputs!["audio" => tensor])
                    .map_err(|e| e.to_string())?;
                let (shape, sal) = outs["salience"]
                    .try_extract_tensor::<f32>()
                    .map_err(|e| e.to_string())?;
                let t = shape[1] as usize;
                Ok((0..t)
                    .map(|i| fcpe_decode_frame(&sal[i * 360..(i + 1) * 360], cents, FCPE_VOICING_THRESHOLD))
                    .collect())
            }
        }
    }

    /// One 160 ms chunk (2560 samples @16k) in, 2560 converted samples out.
    pub fn convert(&mut self, input: &[f32], out: &mut Vec<f32>) -> Result<(), String> {
        let n = input.len();
        self.ring.drain(..n.min(self.ring.len()));
        self.ring.extend_from_slice(input);
        let ring = self.ring.clone();
        let geo = self.geo;

        let audio_t = ort::value::Tensor::from_array((vec![1usize, geo.window], ring.clone()))
            .map_err(|e| e.to_string())?;
        let outs = self
            .cv
            .run(ort::inputs!["audio" => audio_t])
            .map_err(|e| e.to_string())?;
        let (fshape, fdata) = outs["feats"]
            .try_extract_tensor::<f32>()
            .map_err(|e| e.to_string())?;
        let feats = Array3::from_shape_vec(
            (
                fshape[0] as usize,
                fshape[1] as usize,
                fshape[2] as usize,
            ),
            fdata.to_vec(),
        )
        .map_err(|e| e.to_string())?;
        drop(outs);

        let mut f0 = self.f0(&ring)?;
        if matches!(self.pitch, Pitch::Rmvpe { .. }) {
            f0.remove(0); // drop the center-pad edge frame -> p_len values
        }
        f0.truncate(geo.p_len);
        let f0 = fill_unvoiced(&f0);
        let pitch: Vec<i64> = f0.iter().map(|&hz| f0_to_coarse(hz)).collect();

        // Deterministic stand-in for the flow sampling noise (prototype); a
        // real build feeds fresh Gaussian noise from a seeded RNG here.
        let eps: Vec<f32> = (0..192 * (geo.p_len - geo.flow_head))
            .map(|i| ((i * 2654435761usize) % 1000) as f32 / 1000.0 - 0.5)
            .collect();

        let feat_t = ort::value::Tensor::from_array(feats).map_err(|e| e.to_string())?;
        let pitch_t =
            ort::value::Tensor::from_array((vec![1usize, geo.p_len], pitch)).map_err(|e| e.to_string())?;
        let pitchf_t =
            ort::value::Tensor::from_array((vec![1usize, geo.p_len], f0)).map_err(|e| e.to_string())?;
        let eps_t = ort::value::Tensor::from_array((
            vec![1usize, 192, geo.p_len - geo.flow_head],
            eps,
        ))
        .map_err(|e| e.to_string())?;
        let outs = self
            .netg
            .run(ort::inputs!["feats" => feat_t, "pitch" => pitch_t, "pitchf" => pitchf_t, "eps" => eps_t])
            .map_err(|e| e.to_string())?;
        let (_, a40) = outs["audio"]
            .try_extract_tensor::<f32>()
            .map_err(|e| e.to_string())?;

        // 40k -> 16k linear resample of the newest (160 + 40 overlap) ms
        let cur = resample_linear(a40, geo.out40() * SR_IN / SR_OUT);
        let xf = geo.xf16();
        // Crossfade the overlap with the previous render's tail: every call
        // re-renders the first xf frames of its chunk in the new window
        // context, and mixing both renders of that span hides the NSF
        // excitation restart that made joins click.
        // Emission trails the render by the overlap length: emit the mixed
        // overlap plus the body of the chunk, hold back the new tail.
        let mut mixed = crossfade(&self.tail, &cur[..xf], &self.fade_in);
        mixed.extend_from_slice(&cur[xf..geo.emit16()]);
        self.tail.copy_from_slice(&cur[cur.len() - xf..]);
        *out = mixed;
        Ok(())
    }
}

/// Adapter onto the app's Converter trait (app/src/voicepack.rs). Enabled with
/// `--features voicepack`; kept tiny on purpose so the wiring agent can lift it.
///
/// Rate contract: the engine runs at 16 kHz in and out regardless of the
/// pack's `sample_rate` (the model's internal output rate), so `sample_rate()`
/// returns 16000 and `chunk_samples()` is chunk_ms at that rate.
#[cfg(feature = "voicepack")]
pub struct VoicepackConverter {
    pub engine: Engine,
    pub chunk: usize,
    pub window_ms: u32,
}

#[cfg(feature = "voicepack")]
impl clear_mic::voicepack::Converter for VoicepackConverter {
    fn chunk_samples(&self) -> usize {
        self.chunk
    }
    fn sample_rate(&self) -> u32 {
        SR_IN as u32
    }
    fn latency_hint_ms(&self) -> u32 {
        // Newest output trails the input by window - chunk, and the first
        // output lands one chunk after start: window in total.
        self.window_ms
    }
    fn convert(&mut self, input: &[f32], out: &mut Vec<f32>) -> Result<(), String> {
        self.engine.convert(input, out)
    }
}

/// voicepack::ConverterFactory for the ONNX packs, serving BOTH shipped
/// profiles from one asset dir: the pack's model id picks the profile
/// (`rvc-v2-40k-onnx-w560` quality, `rvc-v2-40k-onnx-w360-int8pc` fast) and
/// the matching shared graphs load lazily, so a build only pays for the
/// profile actually chosen. The per-voice net_g comes from the verified pack
/// folder through its `read` closure, already hash-checked.
#[cfg(feature = "voicepack")]
pub struct RvcOnnxFactory {
    asset_dir: String,
}

#[cfg(feature = "voicepack")]
impl RvcOnnxFactory {
    /// `asset_dir` holds the shared engine graphs for every profile the app
    /// offers (see ENGINE-ONNX.md for the exact file list per profile).
    pub fn new(asset_dir: &str) -> Self {
        Self {
            asset_dir: asset_dir.to_string(),
        }
    }
}

#[cfg(feature = "voicepack")]
impl clear_mic::voicepack::ConverterFactory for RvcOnnxFactory {
    fn supports(&self, model_id: &str) -> bool {
        model_id.starts_with("rvc-v2-40k-onnx")
    }
    fn build(
        &self,
        m: &clear_mic::voicepack::Manifest,
        read: &mut dyn FnMut(&str) -> Option<Vec<u8>>,
    ) -> Result<Box<dyn clear_mic::voicepack::Converter + Send>, String> {
        let profile = parse_profile(&m.model_id)
            .ok_or_else(|| format!("cannot parse a window/profile from {}", m.model_id))?;
        let netg = read("netg.onnx").ok_or("pack has no netg.onnx")?;
        let engine = Engine::load_profile(&self.asset_dir, &profile, &netg)?;
        Ok(Box::new(VoicepackConverter {
            chunk: m.chunk_ms as usize * SR_IN / 1000,
            window_ms: (profile.window * 1000 / SR_IN) as u32,
            engine,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn npy_bytes(shape: &[usize], data: &[f32]) -> Vec<u8> {
        let shape_str = shape
            .iter()
            .map(|d| d.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        let trailing = if shape.len() == 1 { "," } else { "" };
        let dict = format!(
            "{{'descr': '<f4', 'fortran_order': False, 'shape': ({}{}), }}",
            shape_str, trailing
        );
        let mut header = dict.into_bytes();
        let pad = 64 - (10 + header.len() + 1) % 64;
        header.extend(std::iter::repeat_n(b' ', pad));
        header.push(b'\n');
        let mut out = b"\x93NUMPY\x01\x00".to_vec();
        out.extend_from_slice(&(header.len() as u16).to_le_bytes());
        out.extend_from_slice(&header);
        for v in data {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out
    }

    #[test]
    fn npy_roundtrip() {
        let b = npy_bytes(&[2, 3], &[1.0, -2.5, 3.25, 4.0, 5.0, 6.0]);
        let (shape, data) = read_npy_f32_bytes(&b).unwrap();
        assert_eq!(shape, vec![2, 3]);
        assert_eq!(data, vec![1.0, -2.5, 3.25, 4.0, 5.0, 6.0]);
        assert!(read_npy_f32_bytes(b"not an npy").is_err());
        assert!(read_npy_f32_bytes(&b[..b.len() - 4]).is_err());
    }

    #[test]
    fn geometry_matches_exported_w560_and_w360() {
        let g560 = Geometry::for_window(8960);
        assert_eq!(
            (g560.p_len, g560.flow_head, g560.ret_frames(), g560.out40(), g560.xf16(), g560.emit16()),
            (56, 16, 20, 8000, 640, 2560)
        );
        let g360 = Geometry::for_window(5760);
        assert_eq!(
            (g360.p_len, g360.flow_head, g360.ret_frames(), g360.out40()),
            (36, 0, 20, 8000)
        );
    }

    #[test]
    fn crossfade_preserves_identical_renders() {
        // Same span rendered twice identically must come out identical: no
        // amplitude dip at the join.
        let n = 640;
        let v: Vec<f32> = (0..n).map(|i| (i as f32 * 0.05).sin()).collect();
        let mixed = crossfade(&v, &v, &fade_in_ramp(n));
        for (a, b) in mixed.iter().zip(v.iter()) {
            assert!((a - b).abs() < 1e-6);
        }
    }

    #[test]
    fn crossfade_smooths_worst_case_join() {
        // Worst case: the two renders disagree completely (+1 vs -1). The
        // mixed overlap must transition monotonically with bounded slope
        // instead of jumping at the boundary.
        let n = 640;
        let prev = vec![1.0f32; n];
        let cur = vec![-1.0f32; n];
        let mixed = crossfade(&prev, &cur, &fade_in_ramp(n));
        assert!(mixed.windows(2).all(|w| w[1] <= w[0]), "monotonic transition");
        let max_step = mixed.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0f32, f32::max);
        assert!(max_step < 0.05, "bounded slope, got {max_step}");
        assert!(mixed[0] > 0.99, "starts at the previous render");
        assert!(mixed[n - 1] < -0.99, "ends at the current render");
        // A hard join (no crossfade) would step by 2.0 in one sample.
    }

    #[test]
    fn window_parsed_from_model_id() {
        assert_eq!(window_samples_from_model_id("rvc-v2-40k-onnx-w560"), Some(8960));
        assert_eq!(window_samples_from_model_id("rvc-v2-40k-onnx-w360"), Some(5760));
        assert_eq!(window_samples_from_model_id("rvc-v2-40k-onnx"), None);
        assert_eq!(window_samples_from_model_id("rvc-v2-40k-onnx-wabc"), None);
    }

    #[test]
    fn profiles_parse_and_map_to_asset_files() {
        let q = parse_profile("rvc-v2-40k-onnx-w560").unwrap();
        assert_eq!(
            q,
            Profile { window: 8960, variant: "fp32".into() }
        );
        assert_eq!(contentvec_filename(&q), "contentvec.onnx");

        let f = parse_profile("rvc-v2-40k-onnx-w360-int8pc").unwrap();
        assert_eq!(
            f,
            Profile { window: 5760, variant: "int8pc".into() }
        );
        assert_eq!(contentvec_filename(&f), "contentvec_w360_int8pc.onnx");

        let q8 = parse_profile("rvc-v2-40k-onnx-w560-int8pc").unwrap();
        assert_eq!(contentvec_filename(&q8), "contentvec_int8pc.onnx");
        let f32_360 = parse_profile("rvc-v2-40k-onnx-w360").unwrap();
        assert_eq!(contentvec_filename(&f32_360), "contentvec_w360.onnx");

        assert_eq!(parse_profile("rvc-v2-40k-onnx"), None);
        assert_eq!(parse_profile("rvc-v2-40k-onnx-w"), None);
        assert_eq!(parse_profile("rvc-v2-40k-onnx-w360-"), None);
        assert_eq!(parse_profile("rvc-v2-40k-onnx-wabc"), None);
    }

    #[test]
    fn coarse_pitch_bounds_and_midpoint() {
        assert_eq!(f0_to_coarse(0.0), 1);
        assert_eq!(f0_to_coarse(5000.0), 255);
        let a = f0_to_coarse(100.0);
        let b = f0_to_coarse(200.0);
        assert!(a > 1 && b > a && b < 255, "monotone in range: {a} {b}");
    }

    #[test]
    fn unvoiced_frames_are_interpolated() {
        assert_eq!(fill_unvoiced(&[0.0, 0.0]), vec![0.0, 0.0]);
        assert_eq!(fill_unvoiced(&[0.0, 100.0, 0.0, 200.0, 0.0]), vec![100.0, 100.0, 150.0, 200.0, 200.0]);
    }

    #[test]
    fn resample_length_and_endpoints() {
        let src: Vec<f32> = (0..6400).map(|i| i as f32).collect();
        let out = resample_linear(&src, 2560);
        assert_eq!(out.len(), 2560);
        assert!((out[0] - src[0]).abs() < 1e-6);
        assert!((out[2559] - src[6399]).abs() < 1e-6);
        assert!(resample_linear(&[], 10).is_empty());
    }

    #[test]
    fn hann_is_periodic_and_zero_at_start() {
        let h = hann_periodic(1024);
        assert_eq!(h.len(), 1024);
        assert!(h[0].abs() < 1e-7);
        assert!((h[512] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn cents_table_is_368_entries() {
        let c = cents_mapping();
        assert_eq!(c.len(), 368);
        assert!((c[4] - 1997.3794).abs() < 1e-3);
    }

    #[test]
    fn fcpe_grid_matches_torchfcpe() {
        let c = fcpe_cents();
        assert_eq!(c.len(), 360);
        assert!((c[0] - 2051.1488).abs() < 1e-2);
        assert!((c[359] - 9151.29).abs() < 1e-2);
        assert!((c[1] - c[0] - 19.777_55).abs() < 1e-3);
    }

    #[test]
    fn fcpe_decode_matches_python_reference() {
        // Expected values decoded by the export's fcpe_decode.py (numpy,
        // float64) from these exact salience rows.
        let cents = fcpe_cents();
        let th = FCPE_VOICING_THRESHOLD;

        let mut sal = vec![0.0f32; 360];
        sal[100] = 1.0;
        assert!((fcpe_decode_frame(&sal, &cents, th) - 102.4906).abs() < 0.01);

        let mut sal = vec![0.0f32; 360];
        for (off, w) in [0.1f32, 0.4, 1.0, 0.5, 0.2].iter().enumerate() {
            sal[98 + off] = *w;
        }
        assert!((fcpe_decode_frame(&sal, &cents, th) - 102.6504).abs() < 0.01);

        // Negative salience drops out of the weighted mean.
        let mut sal = vec![0.0f32; 360];
        sal[100] = 1.0;
        sal[99] = -5.0;
        sal[101] = -1.0;
        assert!((fcpe_decode_frame(&sal, &cents, th) - 102.4906).abs() < 0.01);

        // Peak below the voicing threshold -> unvoiced.
        assert_eq!(fcpe_decode_frame(&[0.001f32; 360], &cents, th), 0.0);

        // Peak at the top edge bin: clipped indices still decode.
        let mut sal = vec![0.0f32; 360];
        sal[359] = 0.8;
        assert!((fcpe_decode_frame(&sal, &cents, th) - 1975.5).abs() < 0.5);
    }
}
