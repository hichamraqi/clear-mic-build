# Upstream licence texts shipped with the voice engine

Real texts, fetched 2026-12-08 from the upstream repositories. Referenced by
the pack LICENSES.txt files and the release payload's NOTICES.

- LICENSE-rvc.txt — Retrieval-based-Voice-Conversion-WebUI (training software
  and pipeline design), MIT, (c) 2023 liujing04.
  https://github.com/RVC-Project/Retrieval-based-Voice-Conversion-WebUI
- LICENSE-rmvpe.txt — RMVPE pitch extractor (the f0 front end; its official
  weights are exported to rmvpe.onnx), Apache License 2.0.
  https://github.com/Dream-High/RMVPE
- LICENSE-contentvec.txt — ContentVec content embedder (its RVC-converted
  checkpoint is exported to contentvec*.onnx), MIT.
  https://github.com/auspicious3000/contentvec
- LICENSE-onnxruntime.txt — ONNX Runtime, MIT, (c) Microsoft Corporation.
  Pinned to v1.23.2, the version every graph here was tested against.
  https://github.com/microsoft/onnxruntime
- VCTK-NOTICE.txt — CSTR VCTK Corpus, CC BY 4.0 attribution notice (training
  data of the RVC v2 pretrained base weights; not shipped itself).

Note: RMVPE is Apache-2.0, not MIT. Apache-2.0 requires shipping the license
text and stating changes; the ONNX export transforms the weights without
modifying the upstream source, and the export tooling is ours
(voice/engine/export_rvc_onnx.py).

- NOTICE-fastenhancer.md — FastEnhancer student models (mix90, tono9, sala75,
  medium-speech-v9, small, tiny), embedded in the Clear Mic executable. Graphs:
  MIT, (c) 2025 AHN Sung Hwan, https://github.com/aask1357/fastenhancer. Teacher
  used for distillation: Inworld Voice Isolator, Apache License 2.0,
  https://github.com/inworld-ai/voice-isolator. Weights from
  https://huggingface.co/melser/fastenhancer-students-onnx, sha256 per file in
  the notice.
