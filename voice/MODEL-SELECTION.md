# Voice changer: model selection (E0)

Status: research started, nothing benchmarked yet. Sources were read on 2026-12-06. Every claim below is from the linked page. "Unknown" means the page does not say.

The deciding test is Arabic, Egyptian and Moroccan speech, on CPU only. A model that fails Arabic is out, whatever its speed.

## Candidates

| Model | Licence (from page) | Realtime claim (from page) | Size | Arabic | Source |
| --- | --- | --- | --- | --- | --- |
| MeanVC2 (ASLP-lab) | Apache-2.0 (model card section "License & Disclaimer" on the same page; project page also says academic, non-commercial use and consent of speakers) | 110 ms first packet at 40 ms chunks, RTF below 0.633 on one CPU core | 18M parameters | Not tested: paper evaluates only the Mandarin subset of Seed-TTS and Emilia, multilingual and cross-lingual untested. Source encoder is a WeNet Fast-U2++ ASR encoder, so Arabic is a real risk | https://huggingface.co/ASLP-lab/MeanVC2 , https://interspeech-2026-wiki.vercel.app/papers/ma26c_interspeech/ , https://arxiv.org/abs/2606.09050 |
| RVC (Retrieval-based Voice Conversion WebUI) | MIT | Has a realtime GUI | Not on the page | Unknown, needs a test | https://github.com/RVC-Project/Retrieval-based-Voice-Conversion-WebUI |
| Seed-VC | GPL-3.0 | About 300 ms algorithm delay plus about 100 ms device delay | 25M for the realtime model | Unknown, needs a test | https://github.com/Plachtaa/seed-vc |
| kNN-VC | MIT (the repo page label says "Other"; the LICENSE file at https://raw.githubusercontent.com/bshall/knn-vc/master/LICENSE is MIT) | Not claimed on the page | Not on the page | Unknown | https://github.com/bshall/knn-vc |
| FreeVC | MIT | Not claimed on the page | Not on the page | Unknown | https://github.com/OlaWod/FreeVC |
| OpenVoice V2 | MIT | Not claimed on the page | Not on the page | Page lists zero-shot cross-lingual cloning, needs a test | https://github.com/myshell-ai/OpenVoice |

## What this means so far

- GPL-3.0 (Seed-VC) would force the combined app to be GPL if linked in. Treat it as a reference, or run it only as a separate optional pack, until a lawyer-level check says otherwise. This is a flag, not a decision.
- MeanVC2 has the best verified CPU speed claim and an Apache-2.0 model card. Its published tests are Mandarin only, and the ASR-based source encoder may not carry Arabic well. The Arabic test decides it.
- A community ONNX port exists (https://huggingface.co/kiarina/MeanVC2-ONNX) and a GGUF build is described at https://github.com/0xShug0/audio.cpp/blob/main/docs/models/meanvc2.md . Useful for a Windows build without Python. The ONNX page says its speaker encoder is CC BY-SA 3.0, which must be checked at the source before shipping (share-alike).
- The project page asks for explicit consent of source and target speakers and non-commercial use of the demo audio. The app must make the owner's own voice or consented voices the only targets.
- No model has a verified Arabic result yet. That is the main risk.

## MeanVC2 ONNX port: what its page reports (author's numbers, not ours)

Source: https://huggingface.co/kiarina/MeanVC2-ONNX (read 2026-12-07).

- Runs with ONNX Runtime only, 16 kHz, 160 ms chunks (120 ms chunk plus 40 ms look-ahead). During a call it needs four graphs: 56 MB with int8, 167 MB in fp32. `manifest.json` lists a sha256 for every file.
- Speed per 160 ms chunk, median / 95th percentile: Core i9-12900K on Windows 11, int8 15 / 27 ms, fp32 25 / 44 ms. Pixel 6, int8 54 / 97 ms. That is roughly RTF 0.1 on a desktop CPU, well under our 0.7 bar.
- First output after about 330 to 400 ms. That is a lot for a live call and must be judged by the owner.
- int8 differs from the PyTorch original by about 5.7 dB log-spectral distance and moves between ONNX Runtime versions. Pin one version and listen.
- Licence: conversion graphs Apache-2.0. The speaker encoder (only needed to register a new target voice) is CC BY-SA 3.0, 1.3 GB fp32 / 387 MB int8. It is not needed during a call. Embeddings are 256 numbers made once. Whether an embedding made with the CC BY-SA encoder carries share-alike is a legal question I have not answered.
- Responsible use: only reference voices with the consent of their owner. Matches our VOICE-PACK rule.
- Nothing on the page says Arabic works. The source encoder is a Mandarin-trained ASR encoder.

## First measured result (ours): MeanVC2 on Egyptian Arabic

Details and caveats in `voice/bench/arabic-eval/README.md`. 24 FLEURS Egyptian Arabic sentences, int8 ONNX, CPU, Whisper small as the judge.

- Speed: real-time factor 0.195 on a 2-core sandbox, worst chunk 75 ms per 160 ms. Passes the speed bar.
- Content: Whisper character error rate 0.174 on the original clips and 0.497 on the converted clips (word error rate 0.395 and 0.892). Arabic words are largely lost.
- OpenVoice V2 converter on the same clips: character error rate 0.385, word error rate 0.704, offline only, RTF about 0.52. Less loss than MeanVC2 but still large, and not streaming.
- Status: MeanVC2 as released does NOT pass the Arabic test on this evidence. The sample is small and one-sided (female Egyptian read speech, one target voice, weak ASR judge), so this is a strong warning, not a final verdict. Next: run RVC and OpenVoice V2 through the same test, and fp32 MeanVC2 plus a bigger judge.

## Tests that could not run here (2 GB RAM, 2 cores sandbox)

- kNN-VC (WavLM-Large, 1.26 GB weights): the process was killed for memory while loading. Needs a machine with more RAM. Not evaluated.
- Seed-VC (GPL-3.0): the BigVGAN vocoder setup alone took more than a minute per start on 2 cores and the project is GPU oriented. Not evaluated. Its licence is also a problem for a combined app.
- A stronger judge (Whisper medium): killed for memory. The small judge stays; its numbers are a ratio against its own baseline on the unconverted clips.
- RVC: needs a model trained per target voice, so it is not a zero-shot test. Not evaluated.

## Bench plan (CPU, Python, no network at run time)

1. Fixed test set: Egyptian and Moroccan Arabic clips from the owner (kept local, never uploaded), plus a short English control.
2. For each candidate: real-time factor on CPU, first-packet latency at the chunk size it supports, peak memory.
3. Quality: listen test by the owner on the same clips (the owner is blind, so the test is audio only and must not rely on a screen). Also a speaker-similarity score and an Arabic ASR word error rate on the converted clip, to catch speech that sounds fine but changes the words.
4. Pass bar: RTF below 0.7 on the owner's CPU, no word error rate rise above a limit fixed before the run, owner accepts the sound.
5. Licence check of the code, the weights and the training data for each finalist.

## Open items

- Confirm the MeanVC2 weights licence in the repo itself, and the speaker encoder licence at its source.
- kNN-VC licence text.
- Owner's CPU model, to set the real RTF bar.
- Arabic test clips from the owner.
