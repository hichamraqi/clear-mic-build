# clear-mic-engine

Standalone prototype crate for the ONNX voice engine (branch `engine`). The
pipeline, measurements and pack layout are documented in
`../voice/ENGINE-ONNX.md`; this file records the decisions that must not be
lost.

## Decisions and caveats

- **The content embedder MUST be the RVC ContentVec weights, never
  `facebook/hubert-base-ls960`.** RVC v2 models (including the author's
  Applio-trained model) train against the fairseq `hubert_base.pt` /
  ContentVec embedder. The HF `facebook/hubert-base-ls960` checkpoint is a
  different model: features match with cosine similarity ~0.01, and it
  destroys Arabic (CER ~0.9 in the arabic-tests measurements). A verified
  key-by-key conversion of the fairseq checkpoint lives at
  `tools/arabic-quality/convert_hubert_checkpoint.py` on branch
  `arabic-tests`. This crate's graphs were exported from the official RVC
  transformers-format ContentVec (`hubert_base/` from
  lj1995/VoiceConversionWebUI, `HubertModelWithFinalProj`, SHA-256
  `cc8c20f4b90a5207...`; ONNX parity vs the torch parent 1.27e-05). Any
  re-export or re-download must come from the same weights; check the hash in
  `../voice/ENGINE-ONNX.md` when in doubt.
- **the author's model uses Applio's ContentVec embedder, so its runtime embedder
  is contentvec.** Nothing else in the pipeline may substitute for it.
- **Arabic quality:** the arabic-tests branch measured all RVC voices on
  Arabic speech; every voice keeps Arabic intelligible (CER within +/-0.05 of
  the unconverted baseline). The engine is therefore not gated on language.
- **No retrieval index.** Both shipped packs run index_rate=0; the 176 MB
  speaker.index is never read.
- **Two selectable profiles** (`full` = fp32 w560, `fast` = int8 per-channel
  contentvec, same w560 window and same net_g), the author's choice after hearing
  samples on 2026-12-08; the w360+int8 variant was rejected by ear. No
  automatic switching; `voicepack::resolve_profile` errors instead of falling
  back.
- **Pitch tracker: FCPE when the asset dir carries `fcpe.onnx`, else RMVPE.**
  The probe lives in `Engine::load_profile`. FCPE (Scicom-intl/fcpe-onnx,
  MIT) passed parity against our RMVPE pipeline on the test clip (median
  voiced cent error 5.0, voicing agreement 88.6%) and is 15% cheaper per
  chunk end-to-end and ~299 MiB smaller in the payload. Its decode
  (`fcpe_decode_frame`) is unit-tested against the export's Python decoder;
  the voicing threshold is torchfcpe's default 0.006. RMVPE stays the
  fallback so existing asset dirs and the `load_from_bytes` path keep
  working unchanged.
- **Chunk joins are crossfaded.** net_g returns 200 ms per call (160 + 40 ms
  overlap); the overlap is mixed with the previous render's tail
  (raised cosine) so the NSF restart at joins is inaudible. Tests:
  `crossfade_preserves_identical_renders`, `crossfade_smooths_worst_case_join`.
- **Rates:** the engine runs 16 kHz in and out; `pack.json` `sample_rate`
  (40000) is the model's internal rate, metadata only (converter
  `sample_rate()` wins, per the release contract).
