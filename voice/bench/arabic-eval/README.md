# Arabic test of MeanVC2 (ONNX int8), first run

Run on 2026-12-07 in a 2-core Linux sandbox, CPU only. Audio is not stored in the repo.

Setup
- Model: MeanVC2 community ONNX port (https://huggingface.co/kiarina/MeanVC2-ONNX), int8 asr/dit/vocos, 160 ms chunks, 2 ODE steps, host loop `onnx_stream.py` from https://github.com/kiarina/meanvc2_onnx (Apache-2.0, not copied here).
- Source speech: 24 Egyptian Arabic read sentences (each under 10 s, 314 reference words) from FLEURS ar_eg dev, licence CC-BY-4.0 (https://huggingface.co/datasets/google/fleurs). All 24 speakers in the sample are marked FEMALE.
- Target voice: one English male FLEURS clip (11.5 s), speaker embedding from the port's int8 speaker encoder.
- Measure: Whisper small (int8, language forced to Arabic, greedy) transcribes the original clip and the converted clip. WER and CER are against the FLEURS reference text after removing diacritics and unifying common letter forms.

Results (`speed.json`, `asr.json`)
- Speed: mean real-time factor 0.195, median chunk 30 ms, worst chunk 75 ms per 160 ms of audio (sandbox CPU, not the owner's PC).
- Original clips: WER 0.395, CER 0.174 (this is Whisper small's own error on this speech, the baseline).
- Converted clips: WER 0.892, CER 0.497.

Reading
- Speed is fine. Arabic content is not: after conversion Whisper recovers roughly half the characters it recovers from the original. The words are largely lost.
- Caveats: one ASR model that is weak on Arabic, one target voice, female Egyptian sources only, read speech not casual calls, int8 only, no Moroccan sample. A bigger ASR model and an fp32 run would sharpen the number. A listening test by the owner is still the real judge.
- Likely cause: the source encoder is a Mandarin-trained ASR encoder (see MODEL-SELECTION.md), so Arabic phonetics are not carried through.

Re-run: needs `onnxruntime numpy soundfile faster-whisper`, the ONNX files and the FLEURS clips; edit paths at the top of the scripts.

## Second run: OpenVoice V2 tone color converter (same 24 clips, same target, same judge)

Run 2026-12-07, CPU. Code https://github.com/myshell-ai/OpenVoice (MIT), converter checkpoint https://huggingface.co/myshell-ai/OpenVoiceV2 . The converter swaps timbre directly on the spectrogram and uses no text or ASR features. Watermarking was switched off for the test (a stub replaces the `wavmark` import; with an empty message no watermark is added). Results in `asr_openvoice.json`, `speed_openvoice.jsonl`; `run_ov.py` is the script.

- Speed: offline, whole sentence at once, real-time factor about 0.52 on the 2-core sandbox. It is NOT a streaming model as released. A streaming wrapper would need chunking with overlap and would add latency.
- Arabic: original clips WER 0.395 / CER 0.174, converted WER 0.704 / CER 0.385. Better than MeanVC2 (0.892 / 0.497) but still a big loss, and with a weak Arabic judge and one target voice.

| Model | Streaming | Speed (RTF, sandbox) | CER after conversion (original 0.174) | WER after conversion (original 0.395) |
| --- | --- | --- | --- | --- |
| MeanVC2 int8 | yes, 160 ms chunks | 0.195 | 0.497 | 0.892 |
| OpenVoice V2 converter | no (offline) | 0.52 | 0.385 | 0.704 |

Neither shows clean Arabic. Not yet tried: RVC (needs a trained model per target voice), MeanVC2 fp32, a stronger ASR judge, a listening test by the owner.

## Third run: MeanVC2 fp32 (same clips, target and judge)

`asr_meanvc2_fp32.json`, `speed_meanvc2_fp32.jsonl`. Real-time factor about 0.32 on the sandbox. WER 0.889, CER 0.492, against int8 WER 0.892, CER 0.497. So quantization is not the cause of the Arabic loss. The loss is in the model.

## Owner's own clip (Dec 7)

The owner sent one 65 s Arabic voice note (his own voice). It is NOT in this repo and must not be: scripts `hc_run.py`, `hc_tr.py`, `hc_sum.py` expect four 10 s segments in `hc/seg0..3.wav` cut from it. Same setup as above: English male FLEURS clip as target voice, Whisper small as judge. The reference text is the judge's own transcript of the unconverted segment, so these numbers measure how much the conversion damages what the judge can hear, not true accuracy.

| Model | Segments 1 to 3 CER (per segment) | Speaker similarity to target | Similarity to source |
| --- | --- | --- | --- |
| MeanVC2 int8 | 0.65 (0.55, 0.38, 1.02) | 0.50 | 0.21 |
| OpenVoice V2 converter | 0.51 (0.36, 0.32, 0.85) | 0.16 | 0.49 |

- Segment 4 is excluded: the judge returned no text for the unconverted segment (quiet or noisy), so there is no reference.
- Same pattern as the FLEURS test: MeanVC2 changes the voice (similarity to target 0.50) but loses much of the Arabic; OpenVoice keeps more Arabic but the output still sounds mostly like the source (0.49 vs 0.16), so it hardly changes the voice.
- Only 30 s of one speaker, a weak judge, no listening test. Treat as a direction, not a verdict.
- RVC was not run: it needs a voice model trained for each target voice, which this 2 GB, 2-core sandbox cannot do. It needs the owner's PC (or a GPU machine) and the name of the exact model he means.
