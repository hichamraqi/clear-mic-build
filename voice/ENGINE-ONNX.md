# Voice engine: RVC v2 40k over ONNX Runtime, CPU-first (E1)

Branch `engine`. Question answered here: can the packs' RVC v2 models
(`rvc-v2-40k`, hicham's own voice and the six VCTK open voices) run as a real,
low-latency `Converter` (app/src/voicepack.rs) on a normal Windows PC, without
Python and **without the 176 MB retrieval index**?

Answer so far: the full pipeline exports to ONNX cleanly, runs end to end from
both Python (onnxruntime) and Rust (ort crate, ONNX Runtime C library) with
parity against the original PyTorch model, and needs no index. On this 2-core
sandbox it is NOT yet real time (RTF 1.93 full / 1.64 fast, with the join
crossfade); see numbers and what would close the gap. No Windows run has
happened; every number below is from this Linux sandbox (2 vCPU, 2 GB RAM)
and is labelled as such.

## What was built (all new files)

- `voice/engine/export_rvc_onnx.py` — exports the three graphs, fixed shapes:
  - `contentvec.onnx`: audio [1, 8960] @16k -> features [1, 27, 768]
    (RVC v2 = last hidden state of ContentVec; official RVC asset
    `hubert_base`, fp16 checkpoint upcast to fp32 exactly as upstream does).
  - `rmvpe.onnx`: mel [1, 128, 64] -> salience [1, 64, 360] (E2E network only;
    mel front end and cents decode stay in code). Mel basis dumped to
    `rmvpe_mel_basis.npy` (librosa **htk=True**, matching infer/rmvpe.py).
  - `netg.onnx`: features, coarse pitch, continuous f0, flow noise eps ->
    [1, 1, 6400] @40k. `SynthesizerTrnMs768NSFsid.infer` with
    skip_head=40 / return_length=16 baked in, speaker id 0 baked in, NSF
    vocoder noise kept as ONNX RandomNormalLike, flow sampling noise arrives
    as the `eps` input so callers control it.
  - Reference code: RVC-Project/Retrieval-based-Voice-Conversion-WebUI commit
    81eed5e8f68b6bed1789f682fe78cdd324495afc. Toolchain: torch 2.14.1+cpu,
    onnx 1.23.2, onnxruntime 1.23.2, transformers 5.20.2, opset 17.
  - Weights provenance (SHA-256): hubert_base/pytorch_model.bin
    cc8c20f4b90a520757260197a3ff2505705a7adbd20ad9eeaa4e1a9b38442ef5,
    rmvpe.pt 6d62215f4306e3ca278246188607209f09af3dc77ed4232efdd069798c4ec193
    (lj1995/VoiceConversionWebUI on Hugging Face). Exported graphs are NOT in
    the repo; the pack format (VOICE-PACK.md) would list them per file hash.
    The embedder MUST stay the RVC ContentVec weights above: HF
    facebook/hubert-base-ls960 is a different model (feature cosine ~0.01,
    destroys Arabic, CER ~0.9). See engine-rs/README.md for the full caveat
    and the verified fairseq conversion script reference.
- `voice/engine/onnx_adapter.py` — streaming `Converter` for the repo harness
  voice/bench/bench.py, plus a standalone stage-timing mode.
- `engine-rs/` — standalone Rust crate (new directory, no existing file
  touched): `Engine` in src/lib.rs runs the same three graphs through `ort`
  2.0.0-rc.10 with `load-dynamic` (ONNX Runtime 1.23.2 C library), including
  the mel STFT (rustfft) and the RMVPE cents decode in Rust. `engine-bench`
  times chunks exactly like the Deadline guard in voice_stage.rs. The
  `VoicepackConverter` adapter for `voicepack::Converter` is in lib.rs behind
  a `voicepack` feature flag; it needs the app crate, whose `deep_filter`
  path dependency is not vendored on this branch, so it is documented but not
  compiled here. Wiring it in is the wiring agent's call.

## Measured numbers (real runs, this sandbox, 2026-12-08)

Export fidelity vs the PyTorch parents (max abs diff):
- contentvec: 1.27e-05
- rmvpe: 1.86e-07
- net_g: 3.88e-03 (Fp231, 160 ms return) and 0.0108 (hicham, 200 ms return
  with join overlap; audio rms 0.139); deterministic parity graph with baked
  noise, legacy tracer. The first dynamo-exported net_g was rejected: it
  produced a graph ORT refuses to load (Mul type error); the legacy tracer
  graph loads and matches.
- numpy mel front end vs torch MelSpectrogram: 1.43e-06.

Latency, 160 ms chunks, 560 ms window, CPU (2 vCPU sandbox). Numbers BEFORE
the join crossfade (200 ms render per call, see below) were ~12% lower
(full: 275 ms Python / 273 ms Rust); current, with crossfade:
- Full profile (fp32), Python adapter: mean 308 ms per chunk, p95 319,
  max 328. Stage means: contentvec 83 ms, rmvpe+mel 57 ms, net_g 168 ms.
  RTF 1.93.
- Full profile, Rust engine-bench: mean 286 ms, p95 313, RTF 1.79. Output
  sanity: rms 0.180, peak 0.45, zero non-finite samples.
- Fast profile (int8 per-channel contentvec), Python: mean 263 ms, p95 276,
  max 290. Stage means: contentvec 42 ms, rmvpe+mel 55 ms, net_g 166 ms.
  RTF 1.64.
- Python and Rust agree within ~7%, so the cost is in the ONNX Runtime
  kernels, not in glue code. Peak RSS (Python, all three graphs loaded):
  1112 MiB.

Interpretation, stated carefully: RTF 1.72 on a weak shared 2-core sandbox does
not tell us the number on Hicham's i5-10210U (4 cores / 8 threads), and nothing
here has run on Windows. The per-chunk cost scales roughly with cores available
to ORT; a 4-core run and/or int8 ContentVec are the obvious levers (MeanVC2's
author measured ~6x between a Pixel 6 and a desktop i9, for scale reference).
Whether the delay is acceptable is for Hicham's ear anyway: algorithmic delay
is window minus chunk (400 ms) plus compute.

## Design decisions

- **No index, ever.** The 176 MB `hicham.index` is the faiss retrieval file;
  RVC runs natively with index_rate = 0, which only trades some speaker
  similarity. Nothing in the exporter, adapter or Rust crate reads it.
- **Rolling window, take the newest 160 ms.** Each convert() call recomputes
  features for a 560 ms window and keeps the newest 16 generator frames
  (160 ms @40k -> resampled to 16 kHz). This is the same idea as upstream
  realtime RVC (rtrvc.py) and w-okada, simplified.
- **Prototype gaps (known, deliberate):** no SOLA/crossfade between chunks
  (edge clicks expected), linear 40k->16k resampler (the app already depends
  on rubato for a proper one), full-window recompute (no conv-state caching),
  pitch key shift 0 and formant shift 0 baked.

## Hicham's own model as ONNX packs, two selectable profiles

Hicham heard the fp32 and int8/w360 listening samples on 2026-12-08 and chose
to keep BOTH modes selectable in the app; the fast slot then went to w560 +
int8 contentvec after he rejected the w360+int8 sample. Two pack folders of
one voice group:

- `voice/models/hicham-quality/` — profile `"full"`, model_id
  `rvc-v2-40k-onnx-w560`: fp32 graphs, 560 ms window, 308 ms per 160 ms
  chunk (RTF 1.93) in the 2-core sandbox, with join crossfade.
- `voice/models/hicham-fast/` — profile `"fast"`, model_id
  `rvc-v2-40k-onnx-w560-int8pc`: int8 per-channel contentvec + fp32 net_g,
  same 560 ms window, 263 ms per chunk (RTF 1.64) in the same sandbox.

Both packs carry the SAME `netg.onnx` (Git LFS, 105 MiB, one LFS object):
the generator exported from his `hicham_100e_6500s.pth` at w560 geometry with
the 200 ms return length. The profiles differ only in which shared contentvec
the app loads. Each pack has `pack.json` (format 0, sha256 of every file,
`group: "Hicham"`, `profile`), CONSENT.txt and LICENSES.txt.

The 176 MB index is in neither pack and not needed. The shared engine graphs
are app-level assets in one asset dir, not per-pack files. Asset dir layout
(this is what ENGINE_ASSETS points at for scripts/make-payload-list.sh):

- `contentvec.onnx` + `contentvec.onnx.data` — full profile embedder
  (external-data fp32 export)
- `contentvec_int8pc.onnx` — fast profile embedder (single file, int8
  per-channel)
- `rmvpe.onnx` + `rmvpe.onnx.data` — shared pitch extractor (external-data)
- `rmvpe_mel_basis.npy` — shared mel basis (HTK, 128 mel)
- `fcpe.onnx` — FCPE pitch tracker (replaces the two lines above in the Full
  build; engine probes for it and falls back to RMVPE when absent)

All six are uploaded as flat-named assets of the private GitHub Release
`engine-assets-v1` (release id 473127785) on hichamraqi/clear-mic; graph
SHA-256 and sizes are in voice/models/models-manifest.json (filled by the CI
agent at upload). Upload round-trip verified by re-download hash.

## Chunk-join crossfade (added 2026-12-08)

The raw prototype restarted the NSF excitation every call, so chunk joins
clicked (Hicham heard the stutter). Fix: net_g is exported to return
NEW+XF frames (160 + 40 ms); each call crossfades the re-rendered 40 ms
overlap with the previous render's held-back tail (raised cosine), and
emission trails the render by 40 ms. Implemented identically in
voice/engine/onnx_adapter.py and engine-rs (Engine::convert, crossfade(),
fade_in_ramp()); unit tests cover no-dip on identical renders and bounded
slope on a worst-case join. Cost: net_g renders 25% more audio per call
(+32 ms in the sandbox). Latency hint is window + compute, unchanged in
structure. The deterministic eps stand-in is still a prototype gap.

Runtime: ONNX Runtime 1.23.2 C library. Every graph here was exported and
measured against it; the Windows build uses the official
onnxruntime-win-x64-1.23.2.dll (not run here, no Windows claims). Upstream
licence texts (RVC MIT, RMVPE Apache-2.0, ContentVec MIT, ONNX Runtime MIT,
VCTK CC BY 4.0 notice) live in voice/licenses/.

`engine-rs`'s `RvcOnnxFactory` serves both profiles from that one dir: the
pack's model id selects window and variant
(`rvc-v2-40k-onnx-w{ms}[-{variant}]`), shared graphs load from file lazily per
build (so external-data fp32 graphs work), and only the per-voice net_g comes
through the pack's hash-checked reader. `engine-rs/examples/factory_smoke.rs`
runs both real packs end to end. Asset distribution for releases (download vs
LFS; the fp32 graphs total ~740 MB) is a release decision, not made here.

## What remains (not done here)

1. Measure on Hicham's PC (or any 4-core machine): same bench binary works
   anywhere ONNX Runtime runs. This is the number that decides feasibility.
2. net_g quantization is measured dead (int8 gives no speedup on CPU ORT,
   fp16 tooling broken); remaining levers are ORT thread count on his 4-core
   PC and conv-state caching to avoid full-window recompute.
3. DONE: chunk-join crossfade (see above). Still open: proper resampler
   (linear 40k->16k today; the app has rubato).
4. DONE: RvcOnnxFactory implements ConverterFactory; both packs build and run
   through verify_pack (engine-rs/examples/factory_smoke.rs).
5. Arabic: the arabic-tests branch measured all RVC voices keeping Arabic
   intelligible (CER within +/-0.05 of baseline); Hicham's own-listen on his
   PC is still the final check.

## Open VCTK voices exported (2026-12-08, branch engine)

The six open packs (voice/models/open-*, speakers p231, p238, p323, p226,
p274, p311 from the Nekochu/RVC-VCTK_Voice-sample set) are now ONNX engine
packs: model_id rvc-v2-40k-onnx-w560, netg.onnx exported from each .pth with
the same 200 ms return / 40 ms crossfade overlap as the hicham packs. The
.pth files were removed from the packs (the ONNX engine cannot load them);
upstream sources stay recorded in each pack's LICENSES.txt.

Export parity vs the PyTorch parent (synthetic inputs, legacy tracer noise,
same range as the hicham export's 0.011):

| voice | max abs diff | audio rms |
| --- | --- | --- |
| p231 | 0.0058 | 0.089 |
| p238 | 0.0098 | 0.101 |
| p323 | 0.0095 | 0.097 |
| p226 | 0.0038 | 0.150 |
| p274 | 0.0071 | 0.155 |
| p311 | 0.0031 | 0.056 |

All six packs pass verify_pack and the Rust 5-chunk factory_smoke. Quality
still needs Hicham's listening test on his PC; no listening claim here.

## 2-voice Full package (2026-12-08, owner decision)

Full build = hicham-quality + open-fp231 packs, each: fp16 net_g (~53 MiB,
SNR 30.2/30.4 dB vs fp32 on real speech, ~10% slower on CPU: 188 vs 170
ms/call sandbox) + int8pc ContentVec (116 MiB, cosine 0.9856). model_id
rvc-v2-40k-onnx-w560-int8pc for both. hicham-fast retired; fp32 contentvec +
fp32 netgs remain on release engine-assets-v1 as optional add-ons. The other
five open packs keep the fp32 stack. fp16 assets on the release:
netg-hicham-fp16.onnx (sha256 0a07b7b8...), netg-p231-fp16.onnx (af0d26b1...).
## FCPE pitch tracker (2026-12-08, parity passed)

FCPE replaces RMVPE in the Full build. `fcpe.onnx` (47,798,721 B, sha256
1a36aeb24b8695dce42fb18c432deb2ca9cd46567afb1a12e0e16301d524b925) is the
Scicom-intl/fcpe-onnx export (MIT): raw 16 kHz audio in, [1, T, 360] salience
out, front end inside the graph, one f0 per 10 ms frame. The Rust engine
probes `fcpe.onnx` in the asset dir and falls back to `rmvpe.onnx` +
`rmvpe_mel_basis.npy` when absent, so older asset dirs keep working; the
decode (torchfcpe's: salience-weighted mean of 9 bins around the peak,
voicing threshold 0.006) is ported in engine-rs/src/lib.rs
(`fcpe_decode_frame`, unit-tested against the export's Python decoder).

Parity gate vs our RMVPE pipeline, measured per 560 ms window over the 6 s
test clip (2-core sandbox): voicing agreement 88.6% (FCPE marks 60% of frames
voiced vs RMVPE 54%), voiced-pair cent error median 5.0 / p90 55.1 / p99
250.9, gross errors (>300 cents) 1.0% of voiced pairs; external PTDB-TUG
benchmark in the model card has FCPE FFE 0.0413 vs RMVPE 0.0430. Tracker cost
per window: FCPE 15.0 ms vs RMVPE+mel 56.2 ms (Python side); Rust
engine-bench on the Full stack (int8pc ContentVec + fp16 net_g), 10 s
synthetic signal: FCPE 243.6 ms/chunk mean (RTF 1.52) vs RMVPE 286.5 (RTF
1.79) on the same 2-core sandbox - 42.9 ms/chunk (15%) cheaper, output finite
and level-matched. Size: FCPE 45.6 MiB replaces RMVPE 344.6 MiB + mel basis,
saving ~299 MiB in the Full payload. Final quality judge is Hicham's ear on
his own machine, as always.
