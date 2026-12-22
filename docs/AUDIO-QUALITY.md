# Audio quality switches (branch `feat/audio-quality`)

Every quality change is its own switch: read by NVDA as a named checkbox or radio button with its
state, reachable with Tab in one visual order, saved in `%LOCALAPPDATA%\ClearMic\settings.txt`, and
applied without restarting the program. The page is the main window's **Audio quality** button
(`quality_page.rs`); the switches themselves live in `app/src/quality.rs`.

## The rule that shapes everything

**With every new switch off, the output is the current build's output, byte for byte.** That is why
every default is off, and why the chain's "nothing on" path is a plain `copy_from_slice`, with no
reordering of the operations the approved path already had. `Processor::with(&Quality::default())`
builds exactly the parameters the previous build used: attenuation limit 100 (unlimited),
thresholds -15/35/35, post-filter 0, mask MAX.

The owner's first suggestions (attenuation limit 30 dB, hum filter on, level target on) each change
the sound. They are switches he can turn on, not a silent change to the reference he approved; he
asked to hear what changes before any default moves.

## What each switch does

| Switch | Where | Default | Effect |
| --- | --- | --- | --- |
| Model | before everything | DeepFilterNet3 | DFN3, or no model (raw microphone plus the stages below). Changing it mid-session is instant: the built model simply stays idle. |
| Attenuation limit | model | unlimited (100 dB) | How far DFN3 may pull noise down. 30 dB and 20 dB keep more room tone and less muffling. Applied live through `DfTract::set_atten_lim`. |
| Post-filter beta | model | off | DFN3's own residual clean-up, beta 0.01 or 0.02. Applied live through `set_pf_beta`. |
| Mask reduction | model | MAX | MEAN instead of MAX. Part of the decoder graph, so it is read at the next Start; the page says so. |
| Hum filter (fixed) | before the model | off | High-pass 70 Hz (12 dB/octave, Butterworth) plus a narrow notch at 50 Hz (Q 25). |
| Adaptive de-hum (A) | before the model, after the fixed filter | **on** | `hum_tracker.rs` + `vad.rs`: tracks the hum's own fundamental (40-450 Hz, analysis every 100 ms over 200 ms, alpha-beta at 20 Hz/s, lock after 300 ms, -18 dB fundamental / -12 dB harmonics, speech-F0 protection) and notches its harmonic comb. |
| Spectral floor (B) | before the model, after A | **on** | `spectral_floor.rs` + the shared `bands.rs` 64-band grid: minimum-statistics noise estimate over 1.5 s, Wiener gain with a -12 dB floor, 50 ms attack / 200 ms release, fed by A's per-band depths. |
| Presence EQ | after the model | off | +1.5 dB peaking at 4 kHz, Q 0.8. Capped well under 2 dB: he rejected studio enhancement. |
| Level target | after the model | off | Slow trim toward -17 LUFS (inside -18..-16), K-weighted per BS.1770, gated so silence is never amplified. Peaks stay under the 0.89 limiter ceiling, i.e. under -1 dBFS. |
| Dry/wet | after the model | off | 90 % filtered + 10 % of the raw microphone, delayed by the model's own lookahead so the two are aligned. |
| Comfort noise | after the model | off | Pink noise at -55 dBFS in pauses only, faded over 60 ms. |

## Model selector

`quality::Model` today has DeepFilterNet3 and None. The page also states, in plain text, what is not
in the build rather than offering a control that would do nothing:

* **DeepFilterNet2** — the bundled libDF 0.5.6 refuses DFN2 models ("please use v0.3.1"), and no DFN2
  weights are in the repository.
* **RNNoise** — needs its own model file and a C library; neither is in the build.
* **DPDFNet-2 / DPDFNet-8 (48 kHz, ONNX, Apache-2.0)** — recommended next candidate
  (`huggingface.co/Ceva-IP/DPDFNet`), about 10 MB and 14.2 MB, RTF about 1.1x and 2.5x DFN3, 40 ms
  latency instead of 30. Its initial state is **not zeros**: `erb_norm_init` and `spec_norm_init` must
  be read from the ONNX metadata or the audio is wrong. Input `spec` is `[1,1,481,2]` plus a 56436-float
  state. Its STFT matches DFN3's (960 FFT, 480 hop, vorbis window, 48 kHz), so only the delay
  compensation changes (30 ms to 40 ms). It takes `attn_limit_db` (default 12), exposed as "purification
  strength". Weights are Apache-2.0 (attribution/NOTICE required, fine in a closed repo); the paper is
  CC BY-NC-ND and is not redistributed.

Each model needs its own saved settings block, and the default stays DFN3 until he hears the
alternative on his own recording.

## Measurement, on silence not on speech

The hum metric is computed on **pause windows**, not on the whole file: measured over speech, the voice
dominates the total energy and the hum disappears from the numbers. His recording, measured in its
quietest 2 s: 50 Hz -7.7 dB of the silence energy, 100 Hz -14.1, 150 Hz -19.0, 200 Hz -19.3, 250 Hz
-23.6, speech band 300-3400 Hz -12.4, peak near 46.9 Hz (bin resolution 5.86 Hz). So the hum is real,
audible, and louder than the speech band in silence — and it is not a fixed 50 Hz.

## One difference the reviewers must know about

The old loop ran the model when `noise_reduction || voice_path.is_off()`; the new one runs it when
`noise_reduction && model == DeepFilterNet3`. So "every switch off == the current build" holds for the
switch set, but **not** for the case "Noise reduction off and no pitch changer": there the old build
still ran the model and the new one passes the microphone through. That case is a fix, and it is named
here so nobody reads the bit-exact claim as covering it.

## Per-stage timing

`Chain::pre` and `Chain::post` are timed in the audio worker per 10 ms frame; the status line carries
the quality summary. The offline CLI (owned by `feat/offline-harness`) is the place for the full
per-stage breakdown and the bit-exact comparison.
