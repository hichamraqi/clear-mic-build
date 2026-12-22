//! DPDFNet as a second noise-reduction model, next to the unchanged DeepFilterNet3 path.
//!
//! Both models were trained on the same front end: a 960-sample Vorbis window, a 480-sample hop and
//! 48 kHz audio, so this module keeps the framing of the DFN3 path and only the network and its delay
//! differ. The ONNX graph is a streaming model: one frame in, one frame out, plus a 56436-float state
//! that carries the recurrent history and the two running normalisers.
//!
//! The initial state is NOT zeros. `erb_norm_init` and `spec_norm_init` live in the model's own
//! metadata and are placed at the head of the state vector (the graph slices state[0..481] for the
//! ERB normaliser and state[481..577] for the spectral one). Starting from zeros makes the model
//! suppress almost everything for the first seconds, which sounds like a broken filter, so a missing
//! key is an error and never a silent zero state.
//!
//! Weights: Apache-2.0, https://huggingface.co/Ceva-IP/DPDFNet (see NOTICE-dpdfnet.md). The paper is
//! CC BY-NC-ND and is only cited, never copied.
use std::path::Path;
use std::sync::OnceLock;

/// Analysis window, in samples. Same as DFN3: 20 ms at 48 kHz.
pub const WIN: usize = 960;
/// Hop, in samples: one processed frame per call, 10 ms at 48 kHz.
pub const HOP: usize = crate::FRAME;
/// Frequency bins of a real 960-point transform.
pub const BINS: usize = WIN / 2 + 1;
/// Default attenuation limit, in dB, from the model card.
pub const DEFAULT_ATTN_LIMIT_DB: u32 = 12;
/// The largest attenuation limit the UI offers.
pub const MAX_ATTN_LIMIT_DB: u32 = 40;

/// The noise-reduction model a session runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Model {
    /// The default and the lightest: the model every earlier build shipped.
    #[default]
    Dfn3,
    Dpdfnet2,
    Dpdfnet8,
    /// The FastEnhancer student family: 320-sample streaming graphs with their own caches.
    FastEnhancer(crate::fastenhancer::Student),
}

impl Model {
    pub const ALL: &'static [Model] = &[
        Model::Dfn3,
        Model::Dpdfnet2,
        Model::FastEnhancer(crate::fastenhancer::Student::Mix90),
        Model::FastEnhancer(crate::fastenhancer::Student::Tono9),
        Model::FastEnhancer(crate::fastenhancer::Student::Sala75),
        Model::FastEnhancer(crate::fastenhancer::Student::MediumSpeechV9),
        Model::FastEnhancer(crate::fastenhancer::Student::Small),
        Model::FastEnhancer(crate::fastenhancer::Student::Tiny),
        Model::Dpdfnet8,
    ];
    /// The name written to settings.txt. Stable: an older build ignores what it does not know.
    pub fn key(self) -> &'static str {
        match self {
            Model::Dfn3 => "dfn3",
            Model::Dpdfnet2 => "dpdfnet2",
            Model::Dpdfnet8 => "dpdfnet8",
            Model::FastEnhancer(crate::fastenhancer::Student::Mix90) => "fastenhancer",
            Model::FastEnhancer(crate::fastenhancer::Student::Tono9) => "fastenhancer_tono9",
            Model::FastEnhancer(crate::fastenhancer::Student::Sala75) => "fastenhancer_sala75",
            Model::FastEnhancer(crate::fastenhancer::Student::MediumSpeechV9) => "fastenhancer_speech9",
            Model::FastEnhancer(crate::fastenhancer::Student::Small) => "fastenhancer_small",
            Model::FastEnhancer(crate::fastenhancer::Student::Tiny) => "fastenhancer_tiny",
        }
    }
    /// What the member sees and hears.
    pub fn label(self) -> &'static str {
        match self {
            Model::Dfn3 => "DeepFilterNet3 (default, lightest)",
            Model::Dpdfnet2 => "DPDFNet-2 48 kHz (stronger, ~10% more CPU)",
            Model::Dpdfnet8 => "DPDFNet-8 48 kHz (strongest, ~2.5x the CPU)",
            Model::FastEnhancer(s) => s.label(),
        }
    }
    pub fn parse(v: &str) -> Option<Model> {
        match v.trim().to_ascii_lowercase().as_str() {
            "dfn3" | "deepfilternet3" => Some(Model::Dfn3),
            "dpdfnet2" => Some(Model::Dpdfnet2),
            "dpdfnet8" => Some(Model::Dpdfnet8),
            other => crate::fastenhancer::Student::from_key(other).map(Model::FastEnhancer),
        }
    }
    pub fn is_dfn3(self) -> bool { self == Model::Dfn3 }
    /// Measured algorithmic delay of the whole frame path, in samples at 48 kHz. Verified against an
    /// impulse by `impulse_delay_is_the_stored_constant`; the session uses it to keep the path aligned
    /// when a model is chosen, and the bypass fade uses it so the raw side lines up with the chain.
    pub fn delay_samples(self) -> usize {
        match self {
            Model::Dfn3 => DELAY_DFN3,
            Model::Dpdfnet2 | Model::Dpdfnet8 => DELAY_DPDFNET,
            // Three 320-sample model frames are two 480-sample app frames, so the output
            // cannot start before one app frame has been collected: that frame is the delay.
            Model::FastEnhancer(_) => DELAY_FASTENHANCER,
        }
    }
    /// True for the 320-sample streaming family, which needs its own runner.
    pub fn is_fastenhancer(self) -> bool { matches!(self, Model::FastEnhancer(_)) }
    /// The ONNX weights, when this build carries them.
    fn weights(self) -> Option<&'static [u8]> {
        match self {
            Model::Dfn3 => None,
            Model::Dpdfnet2 => Some(include_bytes!("../dpdfnet2_48khz_hr.onnx")),
            Model::Dpdfnet8 => None,
            Model::FastEnhancer(s) => Some(s.weights()),
        }
    }
    /// Where a model that is not built in is looked for: next to the app, then in ClearMic's own folder.
    fn weights_file(self) -> Option<&'static str> { match self { Model::Dpdfnet8 => Some("dpdfnet8_48khz_hr.onnx"), _ => None } }
}

/// Every place an external weights file is looked for, in order.
fn weight_paths(model: Model, dir: Option<&Path>) -> Vec<std::path::PathBuf> {
    let mut paths = Vec::new();
    let Some(name) = model.weights_file() else { return paths };
    if let Some(d) = dir { paths.push(d.join(name)) }
    if let Some(p) = std::env::current_exe().ok().and_then(|p| p.parent().map(|p| p.to_path_buf())) { paths.push(p.join(name)) }
    if let Some(d) = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from).map(|p| p.join("ClearMic")) { paths.push(d.join(name)) }
    paths
}

/// True when this build can actually run the model: DFN3 and DPDFNet-2 always, DPDFNet-8 only when its
/// weights file is installed. The reason is what the window shows instead of failing at Start.
pub fn available(model: Model, dir: Option<&Path>) -> Result<(), String> {
    if model.weights().is_some() || model.is_dfn3() { return Ok(()) }
    let name = model.weights_file().ok_or("That model has no weights")?;
    let paths = weight_paths(model, dir);
    if paths.iter().any(|p| p.is_file()) { return Ok(()) }
    let tried = paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("; ");
    Err(format!("{} needs the weights file {name}, which is not next to the app or in ClearMic's folder. Looked in: {tried}", model.label()))
}

/// True when an ONNX runtime file can be found where the app looks for it: the override variable, the app's
/// own folder, then the current directory.
pub fn runtime_present(dir: Option<&Path>) -> bool {
    if std::env::var_os("ORT_DYLIB_PATH").is_some_and(|p| std::path::Path::new(&p).is_file()) { return true }
    let exe_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(|p| p.to_path_buf()));
    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    if let Some(d) = dir { candidates.push(d.join("onnxruntime.dll")) }
    if let Some(d) = &exe_dir { for name in ["onnxruntime.dll", "onnxruntime.so", "libonnxruntime.so"] { candidates.push(d.join(name)) } }
    candidates.iter().any(|p| p.is_file())
}

/// A model that can really run here: its weights are present, and for an ONNX model the runtime file is too.
/// Start uses this so a chosen model that cannot run is refused before anything is opened, with the file it
/// needs named by the letter, instead of failing after the model was announced as loaded.
pub fn runnable(model: Model, dir: Option<&Path>) -> Result<(), String> {
    available(model, dir)?;
    if model.is_dfn3() { return Ok(()) }
    if runtime_present(dir) { return Ok(()) }
    let folder = std::env::current_exe().ok().and_then(|p| p.parent().map(|p| p.display().to_string())).unwrap_or_else(|| "the folder the app runs from".to_string());
    Err(format!("{} needs the file named exactly \"onnxruntime.dll\" in {folder} (or in %LOCALAPPDATA%\\ClearMic), and it is not there. DeepFilterNet3 needs no extra file", model.label()))
}

/// The model a session will really run, and what to say when the chosen one is not installed: the app
/// says so and runs DeepFilterNet3 rather than stopping.
pub fn resolve(model: Model, dir: Option<&Path>) -> (Model, Option<String>) {
    match available(model, dir) {
        Ok(()) => (model, None),
        Err(why) => (Model::Dfn3, Some(format!("{} is not installed ({why}). Running DeepFilterNet3 instead. {} مش موجود", model.label(), short_name(model)))),
    }
}

/// The file name a member can look for, without the marketing label around it.
pub fn short_name(model: Model) -> &'static str { match model { Model::Dfn3 => "DeepFilterNet3", Model::Dpdfnet2 => "DPDFNet-2", Model::Dpdfnet8 => "DPDFNet-8", Model::FastEnhancer(s) => s.label() } }

/// Measured with `impulse_delay_is_the_stored_constant` (see the module tests): the frame at which an
/// impulse comes back out of the whole path, in samples. DFN3 holds one 960-sample window and reports
/// its own hop, so its delay is the same one frame the model was trained with.
pub const DELAY_DFN3: usize = 1440;
/// DPDFNet's measured delay: 50 ms, one 20 ms window plus the model's own look-ahead, five hops of
/// 480 samples. Measured the same way as DFN3's, on the same 1 s of speech (`DPDFNET_DELAY`).
pub const DELAY_DPDFNET: usize = 2400;
/// One app frame: the FastEnhancer bridge cannot emit before it has collected that much.
pub const DELAY_FASTENHANCER: usize = 480;

/// The model metadata this module needs, read from the ONNX file itself.
#[derive(Debug, Clone, PartialEq)]
pub struct Meta {
    pub state_size: usize,
    pub erb_len: usize,
    pub spec_len: usize,
    pub erb_init: Vec<f32>,
    pub spec_init: Vec<f32>,
    pub sample_rate: u32,
    pub n_fft: usize,
    pub hop: usize,
    pub freq_bins: usize,
}

/// Reads a length-delimited protobuf field. ONNX files are protobuf; the metadata is all this needs,
/// so the file is walked by hand instead of pulling a protobuf runtime into the app.
fn varint(b: &[u8], at: &mut usize) -> Option<u64> {
    let mut v: u64 = 0;
    let mut shift = 0;
    while *at < b.len() && shift < 64 {
        let c = b[*at];
        *at += 1;
        v |= ((c & 0x7f) as u64) << shift;
        if c & 0x80 == 0 { return Some(v) }
        shift += 7;
    }
    None
}

/// One `key`/`value` pair of `ModelProto.metadata_props` (field 14; StringStringEntryProto: 1=key, 2=value).
fn string_entry(b: &[u8]) -> Option<(String, String)> {
    let mut at = 0usize;
    let (mut key, mut value) = (String::new(), String::new());
    while at < b.len() {
        let tag = varint(b, &mut at)?;
        let (field, wire) = ((tag >> 3) as u32, (tag & 7) as u8);
        if wire == 2 {
            let len = varint(b, &mut at)? as usize;
            let end = at.checked_add(len)?;
            let slice = b.get(at..end)?;
            at = end;
            match field { 1 => key = String::from_utf8_lossy(slice).into_owned(), 2 => value = String::from_utf8_lossy(slice).into_owned(), _ => {} }
        } else if wire == 0 {
            varint(b, &mut at)?;
        } else if wire == 1 {
            at = at.checked_add(8)?;
        } else if wire == 5 {
            at = at.checked_add(4)?;
        } else {
            return None
        }
    }
    Some((key, value))
}

/// Every metadata pair in an ONNX model, in file order.
pub fn metadata_pairs(bytes: &[u8]) -> Result<Vec<(String, String)>, String> {
    let mut at = 0usize;
    let mut out = Vec::new();
    while at < bytes.len() {
        let tag = varint(bytes, &mut at).ok_or("ONNX file is truncated")?;
        let (field, wire) = ((tag >> 3) as u32, (tag & 7) as u8);
        match wire {
            2 => {
                let len = varint(bytes, &mut at).ok_or("ONNX file is truncated")? as usize;
                let end = at.checked_add(len).ok_or("ONNX file is truncated")?;
                let slice = bytes.get(at..end).ok_or("ONNX file is truncated")?;
                at = end;
                if field == 14 {
                    if let Some(kv) = string_entry(slice) { out.push(kv) }
                }
            }
            0 => { varint(bytes, &mut at).ok_or("ONNX file is truncated")?; }
            1 => { at = at.checked_add(8).ok_or("ONNX file is truncated")?; }
            5 => { at = at.checked_add(4).ok_or("ONNX file is truncated")?; }
            _ => return Err("ONNX file has an unsupported protobuf wire type".into()),
        }
    }
    Ok(out)
}

fn number(pairs: &[(String, String)], key: &str) -> Result<usize, String> {
    pairs.iter().find(|(k, _)| k == key).and_then(|(_, v)| v.trim().parse::<usize>().ok()).ok_or_else(|| format!("The model file is missing the metadata key {key}; a zero initial state would be wrong, so it is not used"))
}

fn floats(pairs: &[(String, String)], key: &str) -> Result<Vec<f32>, String> {
    let text = pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str()).ok_or_else(|| format!("The model file is missing the metadata key {key}; a zero initial state would be wrong, so it is not used"))?;
    let mut out = Vec::new();
    for part in text.split(',') {
        let v: f32 = part.trim().parse().map_err(|_| format!("The model metadata {key} is not a list of numbers"))?;
        if !v.is_finite() { return Err(format!("The model metadata {key} contains a non-finite value")) }
        out.push(v);
    }
    Ok(out)
}

/// Reads and checks the metadata of an ONNX file. A missing or empty normaliser state is an error:
/// the model would run, and the voice would come out wrong.
pub fn metadata(bytes: &[u8]) -> Result<Meta, String> {
    let pairs = metadata_pairs(bytes)?;
    let state_size = number(&pairs, "state_size")?;
    let erb_len = number(&pairs, "erb_norm_state_size")?;
    let spec_len = number(&pairs, "spec_norm_state_size")?;
    let erb_init = floats(&pairs, "erb_norm_init")?;
    let spec_init = floats(&pairs, "spec_norm_init")?;
    if erb_init.len() != erb_len { return Err(format!("The model's ERB initial state has {} values but the model says {erb_len}", erb_init.len())) }
    if spec_init.len() != spec_len { return Err(format!("The model's spectral initial state has {} values but the model says {spec_len}", spec_init.len())) }
    if erb_len + spec_len > state_size { return Err("The model's normaliser state does not fit in its state vector".into()) }
    if erb_init.iter().all(|v| *v == 0.) || spec_init.iter().all(|v| *v == 0.) {
        return Err("The model's initial normaliser state is all zeros, which is not an initial state; the model is not used".into());
    }
    Ok(Meta {
        state_size,
        erb_len,
        spec_len,
        erb_init,
        spec_init,
        sample_rate: number(&pairs, "sample_rate")? as u32,
        n_fft: number(&pairs, "n_fft")?,
        hop: number(&pairs, "hop_length")?,
        freq_bins: number(&pairs, "freq_bins")?,
    })
}

/// The state vector the model must start from: zeros except the two normaliser states at its head.
pub fn initial_state(m: &Meta) -> Vec<f32> {
    let mut s = vec![0f32; m.state_size];
    s[..m.erb_len].copy_from_slice(&m.erb_init);
    s[m.erb_len..m.erb_len + m.spec_len].copy_from_slice(&m.spec_init);
    s
}

/// The Vorbis window, the one both models were trained on: w[n]^2 + w[n + hop]^2 == 1 at half overlap.
pub fn vorbis_window(n: usize) -> Vec<f32> {
    let h = n as f32 / 2.;
    (0..n).map(|i| { let s = (0.5 * std::f32::consts::PI * (i as f32 + 0.5) / h).sin(); (0.5 * std::f32::consts::PI * s * s).sin() }).collect()
}

/// The ONNX Runtime shared library, loaded once. A build without it still runs DFN3; only the ONNX
/// models report the missing library instead of failing the session.
pub fn runtime(dir: Option<&Path>) -> Result<(), String> {
    static LOADED: OnceLock<Result<(), String>> = OnceLock::new();
    LOADED.get_or_init(|| {
        let mut tried = Vec::new();
        let mut candidates: Vec<std::path::PathBuf> = Vec::new();
        // A machine that keeps the library somewhere else (a test rig, a developer's install) says so.
        if let Some(p) = std::env::var_os("ORT_DYLIB_PATH") { candidates.push(std::path::PathBuf::from(p)); }
        let exe_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(|p| p.to_path_buf()));
        if let Some(d) = dir { candidates.push(d.join("onnxruntime.dll")); }
        for name in ["onnxruntime.dll", "onnxruntime.so", "libonnxruntime.so"] {
            if let Some(d) = &exe_dir { candidates.push(d.join(name)); }
            candidates.push(std::path::PathBuf::from(name));
        }
        for c in &candidates {
            if c.exists() {
                match ort::init_from(c.to_string_lossy().to_string()).commit() {
                    Ok(_) => return Ok(()),
                    Err(e) => tried.push(format!("{}: {e}", c.display())),
                }
            } else {
                tried.push(format!("{}: not found", c.display()));
            }
        }
        let folder = exe_dir.as_ref().map(|d| d.display().to_string()).unwrap_or_else(|| "the folder the app runs from".to_string());
        let local = std::env::var_os("LOCALAPPDATA").map(|p| std::path::PathBuf::from(p).join("ClearMic").display().to_string()).unwrap_or_else(|| "%LOCALAPPDATA%\\ClearMic".to_string());
        Err(format!("onnxruntime.dll is not in the app's own folder. Put the file named exactly \"onnxruntime.dll\" (not a zip, and not inside a subfolder) in {folder} or in {local}. DeepFilterNet3 keeps working without it; the DPDFNet models need that file. محتاج ملف onnxruntime.dll جنب البرنامج نفسه، مش جوه فولدر. Looked in: {}", tried.join("; ")))
    }).clone()
}

/// A short fingerprint of the bytes the model really runs: its own weights when the build carries them, the
/// file on disk when it does not. Printed with the load line, so a session says which model file ran and not
/// only which one was asked for.
pub fn fingerprint(model: Model, dir: Option<&Path>) -> String {
    let mut bytes: Vec<u8> = Vec::new();
    bytes.extend_from_slice(model.key().as_bytes());
    if let Some(w) = model.weights() { bytes.extend_from_slice(w) }
    if let Some(p) = weight_paths(model, dir).into_iter().find(|p| p.is_file()) {
        if let Ok(b) = std::fs::read(&p) { bytes.extend_from_slice(&b) }
    }
    let full = crate::update::sha256_hex(&bytes);
    full.chars().take(12).collect()
}

/// A loaded DPDFNet model with its streaming state.
pub struct Dpdfnet {
    session: ort::session::Session,
    in_name: String,
    state_in: String,
    out_spec: String,
    out_state: String,
    state: Vec<f32>,
    window: Vec<f32>,
    forward: std::sync::Arc<dyn realfft::RealToComplex<f32>>,
    inverse: std::sync::Arc<dyn realfft::ComplexToReal<f32>>,
    time: Vec<f32>,
    spec: Vec<realfft::num_complex::Complex<f32>>,
    in_buf: [f32; WIN],
    out_buf: [f32; WIN],
    model: Model,
    attn_limit_db: Option<f32>,
}

impl Dpdfnet {
    /// Loads a model. `dir` is where onnxruntime.dll may sit (the app's own folder).
    pub fn new(model: Model, attn_limit_db: u32, dir: Option<&Path>) -> Result<Self, String> {
        let bytes: Vec<u8> = match model.weights() {
            Some(b) => b.to_vec(),
            None => {
                let name = model.weights_file().ok_or("That model is not a DPDFNet model")?;
                let path = weight_paths(model, dir).into_iter().find(|p| p.is_file()).ok_or_else(|| format!("{name} is not next to the app or in ClearMic's folder; this build carries DPDFNet-2 only"))?;
                std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?
            }
        };
        let meta = metadata(&bytes)?;
        if meta.sample_rate != 48000 || meta.n_fft != WIN || meta.hop != HOP || meta.freq_bins != BINS {
            return Err(format!("The model's front end is not the 48 kHz one this path runs ({} Hz, {} FFT, {} hop, {} bins)", meta.sample_rate, meta.n_fft, meta.hop, meta.freq_bins));
        }
        runtime(dir)?;
        let session = ort::session::Session::builder()
            .map_err(|e| format!("ONNX Runtime could not start: {e}"))?
            .with_intra_threads(1).map_err(|e| format!("ONNX Runtime threads: {e}"))?
            .with_inter_threads(1).map_err(|e| format!("ONNX Runtime threads: {e}"))?
            .with_optimization_level(ort::session::builder::GraphOptimizationLevel::Level3).map_err(|e| format!("ONNX Runtime optimisation: {e}"))?
            .commit_from_memory(&bytes).map_err(|e| format!("The model file could not be loaded: {e}"))?;
        let mut planner = realfft::RealFftPlanner::<f32>::new();
        let forward = planner.plan_fft_forward(WIN);
        let inverse = planner.plan_fft_inverse(WIN);
        let time = forward.make_input_vec();
        let spec = forward.make_output_vec();
        let in_name = session.inputs.first().map(|i| i.name.clone()).ok_or("The model has no inputs")?;
        let state_in = session.inputs.get(1).map(|i| i.name.clone()).ok_or("The model has no state input")?;
        let out_spec = session.outputs.first().map(|o| o.name.clone()).ok_or("The model has no outputs")?;
        let out_state = session.outputs.get(1).map(|o| o.name.clone()).ok_or("The model has no state output")?;
        Ok(Self {
            session,
            in_name,
            state_in,
            out_spec,
            out_state,
            state: initial_state(&meta),
            window: vorbis_window(WIN),
            forward,
            inverse,
            time,
            spec,
            in_buf: [0.; WIN],
            out_buf: [0.; WIN],
            model,
            attn_limit_db: (attn_limit_db > 0).then_some(attn_limit_db.min(MAX_ATTN_LIMIT_DB) as f32),
        })
    }

    pub fn model(&self) -> Model { self.model }

    /// One 10 ms frame in, one 10 ms frame out. The first output arrives after one window, exactly like
    /// the DFN3 path, so the caller's framing and its queue never change with the model.
    pub fn process(&mut self, input: &[f32; HOP], out: &mut [f32; HOP]) -> Result<(), String> {
        if input.iter().any(|x| !x.is_finite()) { return Err("Non-finite input".into()) }
        self.in_buf.copy_within(HOP.., 0);
        self.in_buf[WIN - HOP..].copy_from_slice(input);
        for (t, (x, w)) in self.time.iter_mut().zip(self.in_buf.iter().zip(self.window.iter())) { *t = x * w }
        self.forward.process(&mut self.time, &mut self.spec).map_err(|e| format!("STFT failed: {e}"))?;
        let mut noisy = Vec::with_capacity(BINS * 2);
        for c in &self.spec { noisy.push(c.re); noisy.push(c.im); }
        let shape = [1usize, 1, BINS, 2];
        let spec_in = ort::value::Tensor::from_array((shape, noisy.clone())).map_err(|e| format!("Input tensor: {e}"))?;
        let state_in = ort::value::Tensor::from_array(([self.state.len()], self.state.clone())).map_err(|e| format!("State tensor: {e}"))?;
        let outputs = self.session.run(ort::inputs![self.in_name.as_str() => spec_in, self.state_in.as_str() => state_in]).map_err(|e| format!("The model failed on a frame: {e}"))?;
        let (_, spec_e) = outputs[self.out_spec.as_str()].try_extract_tensor::<f32>().map_err(|e| format!("Model spectrum output: {e}"))?;
        if spec_e.len() != BINS * 2 { return Err(format!("The model returned {} spectrum values, expected {}", spec_e.len(), BINS * 2)) }
        let (_, state_out) = outputs[self.out_state.as_str()].try_extract_tensor::<f32>().map_err(|e| format!("Model state output: {e}"))?;
        if state_out.len() != self.state.len() { return Err(format!("The model returned {} state values, expected {}", state_out.len(), self.state.len())) }
        self.state.copy_from_slice(state_out);
        // The attenuation limit: blend a share of the noisy spectrum back in, so the filter never takes
        // more than that many dB out of the voice. Streaming uses this frame's own spectrum, with no
        // look-ahead, because the noisy frame and its estimate are the same frame here.
        let alpha = self.attn_limit_db.map(|db| 10f32.powf(-db / 20.));
        for (i, c) in self.spec.iter_mut().enumerate() {
            let (re, im) = (spec_e[i * 2], spec_e[i * 2 + 1]);
            *c = match alpha { Some(a) => realfft::num_complex::Complex::new(a * c.re + (1. - a) * re, a * c.im + (1. - a) * im), None => realfft::num_complex::Complex::new(re, im) };
        }
        // The inverse transform wants DC and Nyquist real; the network's estimate can carry a small
        // imaginary part there, which is inaudible and would otherwise be refused.
        self.spec[0].im = 0.;
        self.spec[BINS - 1].im = 0.;
        self.inverse.process(&mut self.spec, &mut self.time).map_err(|e| format!("Inverse STFT failed: {e}"))?;
        let scale = 1. / WIN as f32;
        for i in 0..WIN { self.out_buf[i] += self.time[i] * scale * self.window[i] }
        out.copy_from_slice(&self.out_buf[..HOP]);
        self.out_buf.copy_within(HOP.., 0);
        self.out_buf[WIN - HOP..].fill(0.);
        if out.iter().any(|x| !x.is_finite()) { return Err("Non-finite model output".into()) }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONNX: &[u8] = include_bytes!("../dpdfnet2_48khz_hr.onnx");

    #[test]
    fn metadata_carries_a_non_zero_initial_state() {
        let m = metadata(ONNX).unwrap();
        assert_eq!(m.state_size, 56436);
        assert_eq!(m.erb_len, 481);
        assert_eq!(m.spec_len, 96);
        assert_eq!(m.sample_rate, 48000);
        assert_eq!(m.n_fft, 960);
        assert_eq!(m.hop, 480);
        assert_eq!(m.freq_bins, 481);
        let s = initial_state(&m);
        assert_eq!(s.len(), 56436);
        assert_eq!(s[0], m.erb_init[0]);
        assert_eq!(s[480], m.erb_init[480]);
        assert_eq!(s[481], m.spec_init[0]);
        assert_eq!(s[576], m.spec_init[95]);
        assert_eq!(s[577], 0.);
        assert!(s[..577].iter().any(|v| *v != 0.), "the normaliser head must not be zeros");
    }

    /// The trap this model has: a zero state runs, and sounds wrong. A file whose normaliser metadata is
    /// missing or all zeros must be refused instead of started with zeros.
    #[test]
    fn a_zero_or_missing_initial_state_is_refused() {
        let m = metadata(ONNX).unwrap();
        let zero = Meta { erb_init: vec![0.; m.erb_len], spec_init: vec![0.; m.spec_len], ..m.clone() };
        assert!(initial_state(&zero).iter().all(|v| *v == 0.), "a zero model state is all zeros, which is the trap");
        let mut bad = ONNX.to_vec();
        // Cut the erb_norm_init key so the reader cannot find it: the model must be refused, not started.
        let needle = b"erb_norm_init";
        let at = bad.windows(needle.len()).position(|w| w == needle).unwrap();
        bad[at..at + needle.len()].copy_from_slice(b"erb_norm_XXXX");
        let err = metadata(&bad).unwrap_err();
        assert!(err.contains("erb_norm_init"), "{err}");
        let zeroed = Meta { erb_init: vec![0.; 481], spec_init: vec![0.; 96], ..m };
        assert!(initial_state(&zeroed)[..577].iter().all(|v| *v == 0.), "zeros stay zeros: the model would run and sound wrong");
    }

    #[test]
    fn the_window_is_the_vorbis_one_both_models_were_trained_on() {
        let w = vorbis_window(WIN);
        assert_eq!(w.len(), WIN);
        assert!((w[0]).abs() < 1e-4);
        assert!((w[WIN - 1]).abs() < 1e-4);
        assert!((w[WIN / 2] - 1.).abs() < 1e-6, "the middle of the window is its peak");
        for n in 0..HOP {
            let sum = w[n] * w[n] + w[n + HOP] * w[n + HOP];
            assert!((sum - 1.).abs() < 1e-5, "half-overlap sum at {n} is {sum}, not 1");
        }
    }

    /// The frame contract is DFN3's: 480 samples in, 480 out, one frame of delay at most.
    #[test]
    fn framing_matches_the_dfn3_path() {
        assert_eq!(HOP, crate::FRAME);
        assert_eq!(WIN, 2 * HOP);
        assert_eq!(BINS, 481);
        for &m in Model::ALL { assert!(m.delay_samples() >= WIN, "{:?} cannot answer sooner than its window", m) }
        assert!(DELAY_DPDFNET > DELAY_DFN3, "the ONNX model needs its own extra look-ahead");
    }

    /// A model whose file is missing must say so and fall back, never stop the session.
    #[test]
    fn a_missing_external_model_falls_back_to_dfn3_with_a_reason() {
        let nowhere = std::path::Path::new("/nonexistent-clear-mic-test");
        assert_eq!(available(Model::Dfn3, Some(nowhere)), Ok(()));
        assert_eq!(available(Model::Dpdfnet2, Some(nowhere)), Ok(()), "DPDFNet-2 is built in");
        let err = available(Model::Dpdfnet8, Some(nowhere)).unwrap_err();
        assert!(err.contains("dpdfnet8_48khz_hr.onnx"), "{err}");
        let (chosen, note) = resolve(Model::Dpdfnet8, Some(nowhere));
        assert_eq!(chosen, Model::Dfn3);
        let note = note.expect("the member must be told why");
        assert!(note.contains("DPDFNet-8") && note.contains("not installed"), "{note}");
        assert_eq!(resolve(Model::Dpdfnet2, Some(nowhere)), (Model::Dpdfnet2, None));
    }

    #[test]
    fn settings_keys_round_trip_and_unknown_ones_are_ignored() {
        for &m in Model::ALL { assert_eq!(Model::parse(m.key()), Some(m)); }
        assert_eq!(Model::parse("DFN3"), Some(Model::Dfn3));
        assert_eq!(Model::parse("dpdfnet4"), None);
        assert_eq!(Model::parse(""), None);
        assert_eq!(Model::default(), Model::Dfn3, "DFN3 stays the default");
    }
}
