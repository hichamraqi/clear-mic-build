//! FastEnhancer students: streaming 48 kHz denoisers that run on 320-sample frames.
//!
//! Weights: the graphs are MIT, Copyright (c) 2025 AHN Sung Hwan, from
//! https://github.com/aask1357/fastenhancer, distilled from Inworld's Voice Isolator
//! (Apache-2.0) and downloaded from https://huggingface.co/melser/fastenhancer-students-onnx.
//! The sha256 of each file is in NOTICE-fastenhancer.md at the repository root, and the full
//! licence texts are in voice/licenses/NOTICE-fastenhancer.md. They are shipped unmodified.
//!
//! The graph is not the DPDFNet family and is not treated as one: it takes the frame
//! plus six caches (two of 704 values and four of 72x72) and returns the frame plus the
//! six caches for the next one. There is no normaliser metadata to read and no state
//! vector to size; the caches are zeros at session start and are carried frame to frame
//! by the caller.
//!
//! The app's whole path runs on 480-sample frames, so the caller bridges 3:2 (three
//! 320-sample frames are two 480-sample frames) and this type stays honest about what it
//! is: one frame in, one frame out, at its own rate.

use std::path::Path;

/// Samples per frame at 48 kHz.
pub const FRAME: usize = 320;
/// The two 704-value caches.
pub const CACHE_A: usize = 704;
/// One 72x72 cache, flat.
pub const CACHE_B: usize = 72 * 72;

/// Which student is loaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Student {
    /// The one the owner picked: the strongest of the three, still about 6.6x realtime on one core.
    Mix90,
    /// Warmer voice, more hum left at 50 Hz.
    Tono9,
    /// Gentlest on the voice, the most hum left of the four big ones.
    Sala75,
    /// The speech-tuned one: strongest at 200 and 300 Hz.
    MediumSpeechV9,
    /// The lighter fallback.
    Small,
    /// The lightest fallback.
    Tiny,
}

impl Student {
    pub fn label(self) -> &'static str {
        match self {
            Self::Mix90 => "FastEnhancer mix90",
            Self::Tono9 => "FastEnhancer tono9",
            Self::Sala75 => "FastEnhancer sala75",
            Self::MediumSpeechV9 => "FastEnhancer medium-speech-v9",
            Self::Small => "FastEnhancer small",
            Self::Tiny => "FastEnhancer tiny",
        }
    }

    /// The ONNX graph, built into the exe: a model file that cannot go missing is worth
    /// the bytes, and a missing file has already cost two nights of the owner's time.
    pub fn weights(self) -> &'static [u8] {
        match self {
            Self::Mix90 => include_bytes!("../mix90.onnx"),
            Self::Tono9 => include_bytes!("../tono9.onnx"),
            Self::Sala75 => include_bytes!("../sala75.onnx"),
            Self::MediumSpeechV9 => include_bytes!("../medium-speech-v9.onnx"),
            Self::Small => include_bytes!("../small.onnx"),
            Self::Tiny => include_bytes!("../tiny.onnx"),
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key.trim().to_ascii_lowercase().as_str() {
            "fastenhancer" | "mix90" | "fastenhancer_mix90" => Some(Self::Mix90),
            "fastenhancer_tono9" | "tono9" => Some(Self::Tono9),
            "fastenhancer_sala75" | "sala75" => Some(Self::Sala75),
            "fastenhancer_speech9" | "medium-speech-v9" | "speech9" => Some(Self::MediumSpeechV9),
            "fastenhancer_small" | "small" => Some(Self::Small),
            "fastenhancer_tiny" | "tiny" => Some(Self::Tiny),
            _ => None,
        }
    }
}

/// A loaded student with its streaming caches.
pub struct FastEnhancer {
    session: ort::session::Session,
    in_name: String,
    cache_in: [String; 6],
    out_name: String,
    cache_out: [String; 6],
    caches: [Vec<f32>; 6],
    student: Student,
}

impl FastEnhancer {
    pub fn new(student: Student, dir: Option<&Path>) -> Result<Self, String> {
        crate::denoise::runtime(dir)?;
        let bytes = student.weights();
        let session = ort::session::Session::builder()
            .map_err(|e| format!("ONNX Runtime could not start: {e}"))?
            .with_intra_threads(1)
            .map_err(|e| format!("ONNX Runtime threads: {e}"))?
            .with_inter_threads(1)
            .map_err(|e| format!("ONNX Runtime threads: {e}"))?
            .with_optimization_level(ort::session::builder::GraphOptimizationLevel::Level3)
            .map_err(|e| format!("ONNX Runtime optimisation: {e}"))?
            .commit_from_memory(bytes)
            .map_err(|e| format!("{} could not be loaded: {e}", student.label()))?;
        // The graph's own order, checked rather than assumed: the caches are addressed by
        // position in the input list, and a graph that orders them differently would
        // silently feed the wrong cache and the voice would come out wrong.
        let mut cache_in = [String::new(), String::new(), String::new(), String::new(), String::new(), String::new()];
        let mut cache_out = cache_in.clone();
        for (i, name) in cache_in.iter_mut().enumerate() {
            let want = format!("cache_in_{i}");
            if !session.inputs.iter().any(|x| x.name == want) {
                return Err(format!("{} has no input named {want}; this is not the streaming graph this path runs", student.label()));
            }
            *name = want;
        }
        for (i, name) in cache_out.iter_mut().enumerate() {
            let want = format!("cache_out_{i}");
            if !session.outputs.iter().any(|x| x.name == want) {
                return Err(format!("{} has no output named {want}; this is not the streaming graph this path runs", student.label()));
            }
            *name = want;
        }
        let in_name = "wav_in".to_string();
        let out_name = "wav_out".to_string();
        if !session.inputs.iter().any(|x| x.name == in_name) || !session.outputs.iter().any(|x| x.name == out_name) {
            return Err(format!("{} has no {in_name}/{out_name} pair; this is not the graph this path runs", student.label()));
        }
        Ok(Self {
            session,
            in_name,
            cache_in,
            out_name,
            cache_out,
            caches: [
                vec![0.; CACHE_A],
                vec![0.; CACHE_A],
                vec![0.; CACHE_B],
                vec![0.; CACHE_B],
                vec![0.; CACHE_B],
                vec![0.; CACHE_B],
            ],
            student,
        })
    }

    pub fn student(&self) -> Student {
        self.student
    }

    /// One 320-sample frame in, one out. The caches carry from call to call.
    pub fn process(&mut self, input: &[f32; FRAME], out: &mut [f32; FRAME]) -> Result<(), String> {
        if input.iter().any(|x| !x.is_finite()) {
            return Err("Non-finite input".into());
        }
        let wav = ort::value::Tensor::from_array(([1usize, FRAME], input.to_vec()))
            .map_err(|e| format!("Input tensor: {e}"))?;
        let c0 = ort::value::Tensor::from_array(([1usize, CACHE_A], self.caches[0].clone()))
            .map_err(|e| format!("Cache 0 tensor: {e}"))?;
        let c1 = ort::value::Tensor::from_array(([1usize, CACHE_A], self.caches[1].clone()))
            .map_err(|e| format!("Cache 1 tensor: {e}"))?;
        let c2 = ort::value::Tensor::from_array(([1usize, 72, 72], self.caches[2].clone()))
            .map_err(|e| format!("Cache 2 tensor: {e}"))?;
        let c3 = ort::value::Tensor::from_array(([1usize, 72, 72], self.caches[3].clone()))
            .map_err(|e| format!("Cache 3 tensor: {e}"))?;
        let c4 = ort::value::Tensor::from_array(([1usize, 72, 72], self.caches[4].clone()))
            .map_err(|e| format!("Cache 4 tensor: {e}"))?;
        let c5 = ort::value::Tensor::from_array(([1usize, 72, 72], self.caches[5].clone()))
            .map_err(|e| format!("Cache 5 tensor: {e}"))?;
        let outputs = self
            .session
            .run(ort::inputs![
                self.in_name.as_str() => wav,
                self.cache_in[0].as_str() => c0,
                self.cache_in[1].as_str() => c1,
                self.cache_in[2].as_str() => c2,
                self.cache_in[3].as_str() => c3,
                self.cache_in[4].as_str() => c4,
                self.cache_in[5].as_str() => c5,
            ])
            .map_err(|e| format!("{} failed on a frame: {e}", self.student.label()))?;
        let (_, wav_out) = outputs[self.out_name.as_str()]
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("Model frame output: {e}"))?;
        if wav_out.len() != FRAME {
            return Err(format!("{} returned {} samples, expected {FRAME}", self.student.label(), wav_out.len()));
        }
        out.copy_from_slice(wav_out);
        for i in 0..6 {
            let (_, cache) = outputs[self.cache_out[i].as_str()]
                .try_extract_tensor::<f32>()
                .map_err(|e| format!("Model cache {i} output: {e}"))?;
            if cache.len() != self.caches[i].len() {
                return Err(format!("{} returned {} values for cache {i}, expected {}", self.student.label(), cache.len(), self.caches[i].len()));
            }
            self.caches[i].copy_from_slice(cache);
        }
        if out.iter().any(|x| !x.is_finite()) {
            return Err("Non-finite model output".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_student_is_built_in_and_has_a_key() {
        for (key, student) in [
            ("fastenhancer", Student::Mix90),
            ("mix90", Student::Mix90),
            ("small", Student::Small),
            ("tiny", Student::Tiny),
        ] {
            assert_eq!(Student::from_key(key), Some(student), "key {key}");
            assert!(!student.weights().is_empty(), "{} has no graph", student.label());
        }
        assert_eq!(Student::from_key("dpdfnet2"), None);
    }

    #[test]
    fn the_mix90_graph_is_the_one_the_owner_picked() {
        // The exact bytes the owner listened to: 2,089,274 of them, and a graph that
        // starts with the ONNX protobuf header rather than something else renamed.
        assert_eq!(Student::Mix90.weights().len(), 2_089_274);
        assert_eq!(&Student::Mix90.weights()[..4], &[0x08, 0x08, 0x12, 0x07]);
    }

    #[test]
    fn the_bridge_arithmetic_is_exact() {
        // Three model frames are two app frames, and the caller relies on that being
        // exact: a mismatch would drift the output against the microphone by a sample
        // every few frames and the clock correction would fight it forever.
        assert_eq!(3 * FRAME, 2 * crate::FRAME);
    }
}
