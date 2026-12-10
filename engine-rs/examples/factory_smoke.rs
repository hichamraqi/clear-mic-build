//! End-to-end smoke test of the voicepack adapter against REAL pack folders.
//!
//! Not run by CI (needs the exported engine graphs and LFS-smudged packs).
//! Local run, from engine-rs/:
//!   ORT_DYLIB_PATH=~/ort-lib/lib/libonnxruntime.so \
//!   ASSET_DIR=~/onnx-out \
//!   cargo run --features voicepack --example factory_smoke -- \
//!     ../voice/models/hicham-quality ../voice/models/open-fp231
//! ASSET_DIR holds the shared engine graphs (contentvec*.onnx, rmvpe.onnx,
//! rmvpe_mel_basis.npy, both profiles). Each argument is a pack folder that
//! passed verify_pack (hashes already checked); each is built and run.

#[cfg(feature = "voicepack")]
fn main() -> Result<(), String> {
    use clear_mic::voicepack::{verify_pack, ConverterFactory};

    let asset_dir = std::env::var("ASSET_DIR").expect("ASSET_DIR=<engine graphs dir>");
    let factory = clear_mic_engine::RvcOnnxFactory::new(&asset_dir);
    let packs: Vec<String> = std::env::args().skip(1).collect();
    assert!(!packs.is_empty(), "usage: factory_smoke <pack dir>...");

    for pack_dir in &packs {
        // Full pack verification: manifest rules + sha256 of every file.
        let m = verify_pack(&mut |p| std::fs::read(format!("{pack_dir}/{p}")).ok())?;
        assert!(
            factory.supports(&m.model_id),
            "factory must claim {}",
            m.model_id
        );
        let mut conv = factory.build(&m, &mut |p| {
            std::fs::read(format!("{pack_dir}/{p}")).ok()
        })?;
        println!(
            "[{pack_dir}] model_id={} chunk_samples={} sample_rate={} latency_hint_ms={}",
            m.model_id,
            conv.chunk_samples(),
            conv.sample_rate(),
            conv.latency_hint_ms()
        );

        // Five chunks of a 220 Hz tone; every output must be full-length, finite.
        let chunk = conv.chunk_samples();
        let mut phase = 0f32;
        let mut out = Vec::new();
        for c in 0..5 {
            let inp: Vec<f32> = (0..chunk)
                .map(|_| {
                    phase += 220.0 * 2.0 * std::f32::consts::PI / 16000.0;
                    phase.sin() * 0.1
                })
                .collect();
            conv.convert(&inp, &mut out)?;
            assert_eq!(out.len(), chunk, "chunk {c}: short output");
            assert!(
                out.iter().all(|v| v.is_finite()),
                "chunk {c}: non-finite output"
            );
            let rms = (out.iter().map(|v| v * v).sum::<f32>() / out.len() as f32).sqrt();
            println!("  chunk {c}: {} samples out, rms {rms:.4}", out.len());
        }
    }
    println!("factory smoke OK ({} pack(s))", packs.len());
    Ok(())
}

#[cfg(not(feature = "voicepack"))]
fn main() {
    eprintln!("run with --features voicepack");
}
