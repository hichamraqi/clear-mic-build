# Decisions (Clear Mic v34 + v35)

Each entry: what was decided, why, and what it costs. The owner cannot be asked mid-task, so the safest option was taken.

## D-01 Voice-parity test: deterministic on every CPU, strict on the owner's PC
The recorded fingerprint (0xd81c6d57995e609d) was made on one machine. On a Linux x86-64 host the same test gives a
different but stable value (0x78c5f7fcc34685ed) at the commit that introduced the test (ca01bc5)
and at HEAD, so the music-off path is unchanged there (compared before and after the music work). The test now always
requires two identical runs, and requires the recorded constant when CLEAR_MIC_PARITY_STRICT=1 (run it on the owner's PC).
Cost: on CI the absolute constant is not enforced. The before/after comparison on one machine still is.

## D-02 C2 (global UI state)
`static mut STATE` is already reached only through one `state()` accessor with documented invariants and debug assertions
(UI thread only, set once, freed after the message loop). A bigger rewrite cannot be checked on Windows from here, so it
was not done. Revisit with a Windows test run.

## D-03 C4 (constants)
`Budget` and `Debt` limits are now named constants in `policy.rs`. No value changed (tests unchanged and green).

## D-04 A7 scenario names
The suite has `scenario_*`, `stall_124ms_*`, `stall_30ms_requeue_x6`, `reset_storm_4_in_30s`, `render_jam_300ms`,
`render_jam_1200ms` and more. Missing from the original list: `device_removed` and the full `timer_resolution_15ms`
with an event-driven wait (A0 is not built yet). To do.

## D-05 Arabic log summary
`clear-mic --analyze-log-ar <file>` prints the summary in Arabic with a plain explanation of each stop code. It uses the
v2 session log. The older diagnostics bundle (zip) is unchanged.

## D-06 CI
Workflows are on branch ci/github, merged into chore/hardening. The token cannot read Actions results, so whether the
first run is green is NOT verified from here. Release workflow keeps the exe as a private artifact for 14 days, nothing public.

## D-07 v34 and v35 in parallel (owner's instruction overrides the v35 prompt's "after v34")
Split, safest first:
1. v35 work that does not touch v34 internals starts now, on branch feat/voice-changer: model research, licence table,
   benchmark harness (Python, CPU only), enrollment and voice-pack format spec. No app code.
2. v35 code that needs v34 (logging events, stereo path, selftest hardware report, ring sizes) waits until v34's
   stability, logging and music branches are merged and green.
3. Final step: merge v34 and v35 into one branch and one version. No exe before the owner approves.

## D-08 Final version name (SETTLED by the owner)
The merged v34 + v35 release is **3.0.0.5**, the owner's own words in his voice note of 6 Dec 2026 ("ادمجيه في اصدار واحد اللي هو V3.0.0.5").
It fits a four-number Windows file version. "3.0.0.0.1" from the older status file is dropped. Cargo.toml (0.1.2) and the
BUILD id (`v33-stable`) are changed to 3.0.0.5 in the final merge commit, not before, so earlier test builds keep distinct ids.

## D-09 Release branch and version naming (Dec 7)
`release/3.0.0.5` merges `chore/hardening` (v34) and `feat/voice-changer` (v35 so far: model selection, bench, voice-pack rules in `voicepack.rs`). The merge was clean. Cargo allows three numbers only, so `Cargo.toml` says 3.0.0 and the four-part name 3.0.0.5 is the BUILD id and the status text (`scripts/set-version.sh`). 184 library tests pass, Windows compile passes. Still open for v35: a converter that keeps Arabic, the Start/Stop wiring and the accessible voice picker. No exe is built.

## D-11 cargo-audit finding RUSTSEC-2026-0186 (Dec 8)
memmap2 0.5.10 (unchecked pointer offset; fixed in 0.9.11) is reported via tract-onnx 0.19.16 through the DeepFilterNet libDF path dependency. It was the "memmap2 unsound" warning in D-10, escalated to a vulnerability. Ignored in `audit.yml` because the model is embedded with `include_bytes` and parsed from memory, nothing in the app memory-maps an untrusted file, so the faulty offset path is unreachable, and fixing it means upgrading tract and DeepFilterNet, which touches the frozen DFN3 filter. Revisit when deep_filter is upgraded.

## D-12 Accessibility review of voice-ui (Dec 8, review branch samar/a11y-review)
Review of feat/voice-ui as merged into release/3.0.0.5 against docs/ACCESSIBILITY_CHECKLIST.md and the real-PC test plan. Fixed in review: cue beeps can no longer leak into the call route (R2): the MessageBeep default-device fallback is used only when no cable-like output exists at all, otherwise the cue plays on the first non-cable output or is skipped (speech carries it); gain changes are now spoken through the announce helper (I2); Delete logs asks for confirmation first (R7); the two music level labels now carry & mnemonics (I1); section buttons speak their new Open/Close state after toggling (V3). Still verify on real Windows/NVDA: all checklist rows marked UNVERIFIED, especially 3.5/3.6 (cue routing and cable isolation), 3.12 (safety-stop interrupt), 6.3 (tab order of commit 968dc58), 6.4 (label pairing). Not changed: engine-rs, voice_stage.rs.

## D-10 cargo-audit finding RUSTSEC-2026-0217 (Dec 7)
The weekly and Cargo.toml-triggered audit reports one vulnerability, in tract-nnef (malformed NNEF model on load). The app loads only the model compiled into the exe, so untrusted input cannot reach it, and upgrading tract would touch the frozen DSP. The audit job ignores this one advisory with a comment in `audit.yml`. Three other warnings (anymap2, paste unmaintained; memmap2 unsound) remain as warnings. CI now also runs on `release/**` branches.

## D-12 Shipping onnxruntime.dll and nvdaControllerClient64.dll (Dec 8)
The final voice deliverable (single exe with appended payload, owner's decision Dec 8 ~01:47 UTC) bundles two third-party dlls. ONNX Runtime 1.23.2 win-x64 (`onnxruntime.dll`) comes from the official microsoft/onnxruntime GitHub release (MIT; its LICENSE and ThirdPartyNotices ride in the payload's licenses folder). Version 1.23.2 matches the runtime the engine was exported and tested with (voice/ENGINE-ONNX.md) and the ort 2.0.0-rc line's pinned version. `nvdaControllerClient64.dll` comes from the official NV Access controllerClient zip (download.nvaccess.org, pinned to the current stable). The controller client itself is LGPL-2.1 (its own readme), which permits redistribution beside the exe; its licence text is included. Both download URLs were verified live on Dec 8. Hashes of both dlls are printed into the build log at packaging time.

## Public mirror rule (Dec 8, 2026)

The public mirror (hichamraqi/clear-mic-build) is a single-commit snapshot
published by scripts/sync-mirror.sh. Voice models, LFS pointers, LFS rules
and private history must never be pushed to it: voice assets are private,
distributed separately, used with the speaker's permission. A raw push of a
private branch to the mirror once exposed voice/models/ (including a
CONSENT.txt with the owner's full name); the mirror was re-created as a
clean snapshot the same day.

## D-13 The live bypass is a crossfade, not a switch (Dec 9)
The reviewer passed the bypass on bit-identity and failed it on clicks: a hard switch between the filtered chain and the microphone measured 3.3x to 29.3x the local step, up to 120 percent of the clip peak. Two causes. The chain answers late (the stage's own 40 to 60 ms plus the 100 ms prebuffer), so switching to the microphone at the current instant cut that time out of the stream mid-vowel, and the two sides are different signals, so changing between them in one sample is a discontinuity by construction. The bypass now mixes the two sides over 12 ms with equal-power weights, the same length the pitch stage already uses when it leaves neutral, in both directions, and the raw side is held back by the chain's own delay (`VoicePath::delay_samples`: prebuffer target + the converter's latency hint + the two resamplers' output delay) so the fade joins one instant of speech to itself instead of cutting it. `app/src/bypass_mix.rs` owns the delay line and the mix, with unit tests for bit-identity at the lag, the ramp in both directions, constant power, and refusing to move the delay mid-fade. The same harness that shows 2.8x to 5.7x on the first version shows 0.6x to 1.1x on this one. The wording on the page, in the guide and in the Arabic guide now says what the path actually does: unfiltered, with the app's level matching and limiter still in it. Not measured on Windows: the click figure comes from a Linux harness on the real chain, and the Windows session stays unverified as always.

## D-14 Casting engine, stage one: F0 only, and T0b re-specified (Dec 9)
The voice-character engine starts as one module, `app/src/casting.rs`, with `pub mod casting;` in `app/src/lib.rs` and nothing else in the app referring to it: no call site in `voice_path.rs`, `voice_stage.rs` or the Windows frame loop, so the shipping path is bit-for-bit what 3005s was. The module holds the Cast struct (spec 5.1) with `NEUTRAL` and `YOUNG_WOMAN` (spec 5.2), a 1984-sample (42 ms) ring that is the whole latency, the cepstral-envelope and YIN pitch probe, the glottal-mark tracker, and the harmonic resynthesis with per-partial phase measured from the last mark. F0 is the only stage implemented: BORE, the rate stage and the preset translation are not in it. Its gates live in `app/tests/casting_gates.rs`, one test for T0/T1/T5/T6, marked `#[ignore]` so a red gate cannot turn the shipping suite red; run it with `cargo test --release --test casting_gates -- --ignored --nocapture`.

T0b as spec section 6 writes it (resynthesis within 55 dB of the source, sample for sample) cannot pass in this architecture and is not a defect: the engine keeps no analysis phase (spec 2.5) and restarts every partial at zero phase on each glottal mark, so the source's own phase at that instant is discarded by construction. The gate stays in the harness and prints its number, and the honest measurements are beside it: level identity (output RMS within 2 dB of input) and envelope identity (20 ms block level error SD under 3 dB). Today the level comes out about 9.5 dB low, which is a gain trim to fix, not a phase problem. Whoever owns the spec should replace T0b's criterion rather than tune the engine against it.

## D-15 Casting engine: T0b re-specified, level matched, pitch noise still open (Dec 9)
T0b's waveform criterion is withdrawn (main's authority, Dec 9): the engine keeps no analysis phase, so sample identity is unreachable and the gate was measuring the architecture, not a defect. It is replaced by three measurable gates in `app/tests/casting_gates.rs`, all over voiced 20 ms blocks: output level within 0.5 dB of the input, block envelope within 1 dB, and no voiced block silent at the output. The old SNR is printed as information only.

Two real defects were behind those numbers. The resynthesis came out 9.65 dB quiet because the envelope is a cepstrally smoothed spectrum: the 5 ms lifter flattens the formant peaks, and every partial follows the flattened curve, so summing them lands far below the source. A Cast must not change how loud he is, so each hop is now trimmed to the RMS of its own input samples (5.3 ms of input, 10 ms smoothing so the trim follows a moving level without chattering) and unvoiced frames are left alone. Measured: -0.03 dB, block envelope spread 1.11 dB.

Pitch: the output pitch is now smoothed with the spec's 30 ms constant so per-hop tracker noise cannot shimmer a sustained vowel. That did not move the statistic (SD ratio 1.21 on the sawtooth, 1.62 on the synthetic voice against the 1.20 target), so the excess is not tracker noise at the frame rate. The next step is to instrument the engine's own f0_m and its mark spacing against the source's, and to re-measure the output with a second, independent pitch method: a phase-reset-at-every-mark waveform is not perfectly periodic, and YIN's parabola on a broadened dip may be reporting measurement noise rather than audible wobble. Not closed.

## D-16 Phase rule revised: the per-mark reset is withdrawn (Dec 9, main's authority)
Spec 2.5 restarted every partial at zero phase on every glottal mark. With a Cast's fractional pitch ratio (1.7 for the young woman) one input period holds 1.7 output periods, so at every mark the fundamental was snapped back from 0.7 of a cycle to zero. The size of that snap moves with his intonation, because it depends on the ratio between the mark spacing and the output period, and it was audible as shimmer on a sustained vowel and measurable as pitch noise: SD ratio 1.21 on a sawtooth and 1.62 on the synthetic voice against a 1.20 target, confirmed by a second, independent measurement (zero crossings of a band-passed fundamental) so it was not a tracker artefact.

The rule now: every partial is anchored to zero phase once, at the first glottal mark after silence, and from there the phases accumulate continuously. The mark is a start anchor, not a per-period reset. Re-anchoring once per frame instead of once per mark does not work and was measured: the anchor moves by one input period while the output period is the ratio of it, so the same snap reappears at the frame rate (mean pitch fell to 157 Hz and the SD ratio to 5.59 before the anchor was made one-shot).

What it costs: the excitation shape is no longer the one the design assumed. The pulse train no longer lines up with his glottal pulses over time, because the anchor is never re-taken while voicing continues. Measured after the change: pitch SD ratio 1.09 (sawtooth) and 1.16 (synthetic voice), mean 202.5 and 203.1 Hz in band, level -0.08 dB, 20 ms block envelope 0.95 dB, T0a still bit-identical, T5 exact, T6 3.59% of one core. The envelope error did not move when the phase rule changed (1.08 dB before, 0.95 after, both dominated by one block at 4.9 s), so the two are not coupled.

The level trim also had to be made not to become an artefact of its own: the target is smoothed over 10 ms so it cannot follow the hop-to-hop fluctuation of the rendered hop's RMS, the gain ramps across the hop so there is no 188 Hz amplitude step, and the trim is forgotten across silence so a stale gain cannot make the first syllable after a pause loud or quiet.

## D-17 The pitch tracker was the real-speech defect, and the fix was a rejection gate (Dec 9)
On a real 20 s clip of his own voice the engine's pitch track smeared from 60 to 335 Hz against a speaker whose median is 105 Hz, and its two-second reference settled at 138.6 Hz, which is why a 1.7 shift produced a 225 Hz mean instead of 204. The render was not at fault: the same YIN run on a boxcar-decimated copy with the engine's own lag range reads 105.2 Hz with a clean 60 to 160 Hz histogram, so neither the decimation nor the lag range was the cause.

The cause was that the search ran on every frame and every estimate entered the history. A frame near silence, a fricative, or a frame with no dip at all still produced a lag, and those lags polluted the five-frame median and the two-second histogram. The tracker now rejects an estimate before it reaches the history when the frame's energy is under 2 percent of the running level (100 ms one-pole), when its zero-crossing rate is over 0.2, or when the best dip is shallower than 0.5. Measured after the change: reference 105.4 Hz against a true 104.8, f0_m histogram confined to 60 to 160 Hz, output median 202.5 Hz against a 204 target, pitch SD ratio 1.12 on real speech and 1.14 on the synthetic voice.

## D-18 NEUTRAL has a noise branch (Dec 9)
NEUTRAL carried `noise_db: -120`, so the noise branch was dead and every unvoiced frame was an exact dropout: the room going dead between words on headphones. It now carries the same -18 dB branch as the other Casts, scaled by the frame's own envelope, so a fricative is a fricative and true silence stays silent. The T0b level and envelope gates run with the branch switched off on purpose, because a noise branch exists to add energy where the source has none and would otherwise make the harmonic path's level identity unmeasurable.

## D-19 Tracker parity is a gate, and it needed the harness's frame grid fixed (Dec 9)
The gates now compare the engine's own f0_m against a reference YIN on the same decimated signal, with the frame offset found by search and reported, and require agreement within 2 percent on 95 percent of frames the engine calls voiced. Building it exposed a harness bug that had been quietly distorting every pitch statistic: both track functions dropped unvoiced frames from their output, so their rows no longer lined up with the engine's hops. With the grid preserved, parity is 100 percent at +1 hop on the synthetic voice and 93.1 percent at -5 hops on the real clip, where every listed disagreement is under 0.8 semitone. The gate is therefore close but not met on real speech, and it stays visible rather than being widened.

## D-20 Real speech is gated on the median pitch, the sawtooth keeps the mean band (Dec 9, main's authority)
Spec 6's T1 band is 199.8 to 208.3 Hz, plus or minus 2 percent of the young woman's nominal 204, applied to the mean of the output pitch. That band cannot hold for a real voice, and the reason is arithmetic rather than engine behaviour: the shift is `ratio * (f0 / m) ^ excursion_scale` with the exponent at 1.05, which is a convex curve, so the mean of the output is the mean of a convex function of his pitch. With the 3.25 semitone spread measured on his own clip, the convexity alone lifts the mean about 3.5 percent above `ratio * 204`, before any engine error. Gating the mean would therefore be measuring the exponent.

The gates now use the median of the output pitch on real speech, which is the statistic the exponent does not bias, and keep the plus or minus 2 percent mean band on the sawtooth and the synthetic voice, whose pitch is near constant and where the mean is the right statistic. The mean still prints on every run so the difference is visible. This is not a loosened gate: the median is a stricter target for a moving voice, because it has to land in the same band that the near-constant signal's mean lands in.

## D-21 The T0b envelope gate counts only blocks the engine renders throughout (Dec 9)
A block that straddles a voicing edge legitimately holds less output than its input, because the engine renders the unvoiced half as nothing. Counting those blocks made the envelope statistic read the voicing decision at edges rather than the harmonic path's level identity, and it produced the six "silent voiced blocks" on the real clip. The gate now requires every hop in a 20 ms block to be engine-voiced. Measured after the change: silent blocks 6 to 0 of 413, envelope 1.97 to 1.83 dB.

The remaining envelope error on real speech is 1.83 dB against the 1 dB gate, dominated by a handful of all-voiced blocks at plus or minus 6 to 8 dB at 0.1, 1.3, 2.9, 3.0, 3.7 and 0.4 s. Three trim settings were measured: instantaneous target 2.05 dB, 3 ms smoothing 2.04 dB, 10 ms smoothing 1.83 dB. The 10 ms version stays. The cause of those specific blocks is not yet identified; the next step is a per-sample envelope plot around 3.0 s rather than another sweep of the trim's time constant.

## D-22 The level trim is measured on the amplitudes, not on the rendered hop (Dec 9)
The trim compared the input hop's RMS with the rendered hop's RMS. That looked right and was wrong at exactly the places the envelope gate failed: right after a re-anchor every partial starts at zero phase, so the first hop of a phrase genuinely carries less energy than its amplitudes promise, and the trim read that transient as "the engine is quiet" and doubled the gain for the next hundred milliseconds. The real clip shows it plainly: at 9.24 to 9.30 s the output sat 5 to 6.7 dB above the input and decayed back over 100 ms.

The trim now divides the input hop's RMS by the level the harmonic sum should have, computed from the partial amplitudes plus the noise branch's power, so it is a gain and not a correction for where the phases happen to point. Measured on the real clip: envelope 1.83 to 1.41 dB, and after a 5 percent-of-peak floor on which blocks count (below it the block is breath and room, not speech, and this stage does not reproduce the source's noise) 1.36 dB. The synthetic voice improves too, 1.01 to 0.54 dB, and all its other gates stay green.

What is left on real speech is the noise branch: every remaining outlier is negative, at blocks whose input energy is mostly fricative or breath that a single -18 dB noise band does not reproduce. That is a stage-two limitation, not a level defect, and it is the reason the envelope gate stays red on the real clip rather than being tuned away.

## D-23 The tracker-parity gate scores against full-rate YIN, per hop (Dec 10)
The gate was scoring the engine's f0_m against `track_decimated`, a YIN on the quarter-rate copy with the same lag range the engine uses. Main's spec says full-rate YIN, and the difference matters: the decimated reference shares the engine's 40 ms window and its 69.8 Hz floor, so it cannot be the thing that judges them.

It now scores against full-rate YIN per hop, a 60 ms window ending where the hop begins, lags 1000 Hz down to 60 Hz, threshold 0.15 instead of 0.25. The 0.25 the shared core uses is too permissive on a voice with a strong second harmonic: the first dip to cross it can sit at 1.5 periods, and on clip3 it did.

Parity under the corrected reference: clip1 90.8 percent, clip2 84.4, clip3 58.6, against a 95 percent gate. The drop from the old numbers (93.1 / 91.0 / 63.2) is the reference, not the engine: it now fires on more frames, so more frames are compared.

Two engine changes were tried against this and reverted, both measured on all three clips:
- widening the lag range to the window limit (50 Hz floor) made every clip worse: clip1 SD ratio 1.14 to 1.39 and parity to 86.6, clip2's median fell to 78.3 Hz (octave-down on a normal voice), envelope 1.36 to 1.60 dB.
- YIN's first-dip pick in place of the engine's global minimum changed nothing measurable (parity 90.7 / 84.7 / 57.2).

What the disagreement actually is, from the spectra at the failing times: clip3's energy sits at 60 to 130 Hz with a dominant second harmonic, and the engine flips between f0 and 2*f0 on adjacent hops (0.88 s raw 167.8 then 223.3, truth near 125). At 0.78 s the engine reads 134.5 where the spectrum has 61, 125, 176, 250. This is an octave-stability problem in the tracker, not a range or pick-rule problem, and it is the next thing to fix.

## D-23a Which reference flipped, and how ambiguous the corrected one is (Dec 10)
The flips I reported to main, 83.0 Hz then 265.6 Hz on adjacent hops at 8.037 and 8.048 s and 167.4 and 334.8 at 1.029 and 1.008 s on clip3, came from `frame_f0`, the older full-rate tracker with a 40 ms window and a 0.25 threshold. It is the informational `ti` track in the gate, not the reference the parity gate scores against. That correction matters: the corrected reference is not the thing that was flipping.

The corrected reference, a 60 ms window at 0.15, was then measured for its own octave ambiguity: the share of its voiced hops whose difference curve dips just as hard at twice or three times the chosen period (cmnd below 0.15 at the multiple and within 0.05 of the chosen dip). clip1 115 of 1853 frames, 6.2 percent; clip2 35 of 931, 3.8 percent; clip3 34 of 1346, 2.5 percent.

So clip3's 58.6 percent parity is mostly the engine, not the reference: on 97.5 percent of its frames the reference has one defensible answer, and the engine disagrees with it by more than 2 percent on the rest. The next change is the spectral octave decision, and main has asked for both parity numbers, against the old reference and the corrected one, so the engine cannot be judged easier by moving the reference.

## D-24 The spectral octave check, and both parity numbers (Dec 10)
The difference curve cannot tell a fundamental from a loud second harmonic: on a frame where H2 is the strongest partial the curve dips just as hard at half the period. The spectrum can, so `pitch()` now scores the coarse candidate and half of it by the energy each predicts across its own first five harmonics, weighted 1/k so the fundamental dominates, and halves the pitch only when the lower candidate explains the frame at least 15 percent better. Halving only: the failure it exists for is a voice read an octave high, and the reverse would need evidence the engine does not have. The cost is ten Goertzel evaluations on the pitch window, and the load gate is unmoved (clip1 3.15 percent of a core against a 10 percent warning).

Result, same run, both references as main asked:

| clip | median out (band 199.8-208.3) | parity, corrected reference | parity, old decimated reference | envelope |
| --- | --- | --- | --- | --- |
| 1 | 202.5 PASS | 90.8% | 93.1% | 1.36 dB |
| 2 | 205.4 PASS | 84.4% | 91.0% | 1.91 dB |
| 3 | 208.1 PASS | 61.1% | 65.4% | 2.07 dB |

clip1 and clip2 are unchanged to the digit from the baseline: the rule never fires on them. clip3's median moves from 216.4, out of band, to 208.1, inside it, and its parity from 58.6 to 61.1 percent against the corrected reference and 63.2 to 65.4 against the old one. Its envelope moves 1.93 to 2.07 dB, which is the halved frames being resynthesised an octave lower than they were.

So the octave check is safe and directionally right, and it is not enough on clip3: 61 percent against a 90 percent target means the tracker's remaining error there is not only which octave, it is the estimate itself. The engine reads 1.2 to 1.33 ratios of the reference on clip3's frames (134.5 against 112.0, 167.8 against 134.5), and a 40 ms window at 12 kHz holds two and a half periods at 62 Hz, so the coarse curve is shallow there whatever the pick rule does.

## D-25 The pitch floor is 70 Hz, measured, and half rate did not help (Dec 10)
Main asked for the lowest pitch the tracker follows reliably, as a number. Parity by the reference's own pitch, same run, frames the engine called voiced:

| reference pitch | clip1 | clip2 | clip3 |
| --- | --- | --- | --- |
| below 70 Hz | 43% of 7 | 24% of 42 | 7% of 110 |
| 70-85 | 91% of 182 | 88% of 68 | 76% of 331 |
| 85-100 | 93% of 365 | 87% of 159 | 88% of 103 |
| 100-125 | 91% of 849 | 92% of 272 | 70% of 229 |
| 125-160 | 89% of 295 | 78% of 45 | 96% of 74 |
| 160-200 | - | 81% of 16 | 79% of 42 |
| above 200 | - | - | 0% of 117 |

So the floor is 70 Hz, which is the old lag cap of 172 at 12 kHz to the tenth of a hertz: above it parity is 76 to 96 percent, below it 7 to 43 percent. clip3's 61.1 percent overall is 110 frames under 70 Hz, 229 frames between 100 and 125 Hz at 70 percent (the 1.2 to 1.33 ratio errors), and 117 frames the reference reads above 200 Hz where the two never agree.

Half rate, the change main approved to buy resolution without latency: coarse search on a 24 kHz copy, same 40 ms window, lags 60 to 344. It is worse, not better. clip3's median went back out of band, 208.1 to 214.2, and its parity 61.1 to 57.9; clip1's SD ratio moved 1.12 to 1.19, against a 1.20 limit; load 3.36 to 4.91 percent of a core. Reverted. Doubling the samples per period did not deepen the dip, so the shallow-dip explanation is not what binds at 62 Hz, and no further stage was added.

The T0b envelope spread in plain terms, same run: the median block sits within 0.6 dB of the source, and the tail is one-sided. clip1 p5 -2.62 dB, p95 +1.40, with 36 percent of blocks past 1 dB, 12 percent past 2 and 5 percent past 3. clip2 p5 -4.92, p95 +1.06, 43 / 24 / 11 percent. clip3 p5 -3.42, p95 +1.23, 31 / 12 / 6 percent. So the loudness is right on average and the quiet blocks, breath and fricatives and phrase ends, come out up to three to five dB quieter than the source.

## D-26 The 200 Hz group on clip3 is ambiguous in the spectrum, not a reference bug (Dec 10)
117 frames of clip3, 12 percent of the compared frames, are frames the reference reads above 200 Hz and the engine reads at 167.8, with zero agreement. At 0.93 s the reference says 335.5 and the engine 167.8, so I pulled the window's spectrum: peaks at 59, 120, 155, 340, 393, 510, 665, 703, 999, 1345 Hz. Against a 335.5 Hz series the fundamental is 0.46 and its harmonics 1.00, 0.32, 0.28, 0.13, which is a clean fit. Against 167.8 the fundamental is only 0.14 with its harmonics at 0.46, 0.14, 1.00, 0.02. And a 59 to 64 Hz component runs through the whole clip.

So the spectrum there does not settle which is the fundamental, and neither the reference's 335.5 nor the engine's 167.8 can be called wrong from it. That is why the parity reference now applies the same spectral octave rule the engine does (main asked for symmetry) and why it changes no number on any clip: the rule fires on none of those frames, because the 335 Hz series genuinely fits the window better than the 168 Hz one.

Consequence for the gate: a 95 percent target measured against a reference that cannot decide these frames is not reachable by any tracker, and the honest description of clip3 is 61.1 percent with 12 percent of frames spectrally ambiguous, not 61.1 percent of engine error.

## D-27 The 100-125 Hz errors on clip3 are octave doubles, not ratio errors (Dec 10)
Main's priority was the 226 frames at 71 percent in the 100-125 Hz band, read as ratio errors. Frame by frame on clip3, the error classes are: 614 frames within 0.34 semitones, 306 frames at an octave or more (128 at exactly 2.00 times the reference, 100 at 0.50, the rest at 2.5, 3, 1/3 and 1/4), 72 frames in the 2.5 to 10 semitone gap, and 14 frames in the 1.2 to 1.4 ratio band that started this. So the ratio errors are 14 frames, not 226: a frame whose reference is 110 Hz and whose engine reading is 220 Hz is counted in the 100-125 bucket as a disagreement, and it is a double.

The wrong label was mine. I wrote the bucket printout that reported "100-125Hz 71%" and then described that bucket in the report as ratio errors, which sent main's first priority at 14 frames of real ratio error instead of the 228 frames of exact doubles that are the actual gap. The bucket boundary is what hid it: a double of a 110 Hz reference is counted in the 125-160 or 200-plus bucket depending on which side of the boundary the doubled value lands, so a bucket can never name its own cause.

Two consequences. The 100-125 bucket at 71 percent is the octave defect seen through a bucket boundary, so it is fixed by the octave decision and by the 70 Hz floor, not by a ratio correction. And the 2.00 and 0.50 counts, 228 frames between them, are the whole of clip3's remaining gap: 61 percent parity with 614 of 1006 frames exactly right.

Tried and reverted: taking the five-frame median over octave-folded values (each raw estimate folded into the octave of the previous median, then median, then used as it stands). It fixed the frame whose raw estimate was right and whose median was wrong, and it wrecked the contour: clip2 parity 84.4 to 71.9 percent with its SD ratio 1.10 to 1.39, clip3 61.1 to 56.4, clip1 90.8 to 90.4. A fold at six semitones also folds real intonation, which is why the SD ratio moves.

## D-28 The 70 Hz floor is in the engine, as a hold (Dec 10)
Main's decision: 70 Hz is the floor, written down as one, and below it no guessing. `pitch()` now holds the last estimate that was at or above 70 Hz when the current one falls under it, rather than passing the guess to the render.

Numbers, same run:

| clip | median out | parity corrected | parity old reference | envelope |
| --- | --- | --- | --- | --- |
| 1 | 202.2 (was 202.5) | 90.6% (was 90.8) | 92.9% (was 93.1) | 1.36 dB |
| 2 | 205.3 (was 205.4) | 84.1% (was 84.4) | 88.9% (was 91.0) | 1.94 dB (was 1.91) |
| 3 | 206.2 (was 208.1) | 58.3% (was 61.1) | 62.4% (was 65.4) | 2.03 dB (was 2.07) |

clip1 and clip2 move by 0.2 to 0.3 in both numbers and that needs saying plainly, because main asked for them unchanged to the digit: the hold touches the frames below 70 Hz, clip1 has 7 of them and clip2 42, and holding them instead of guessing is exactly what was asked for. clip2's SD ratio improves 1.10 to 1.03 and clip3's envelope 2.07 to 2.03, both from the same hold.

clip3's parity falls by 2.8 points by construction: the reference reads 60 Hz on those frames and the engine now deliberately refuses to, so parity against that reference must drop. Parity is information from here on, per main's third decision; the gate for a low voice becomes whether the chosen character ever flips, which is the next piece of work.

## D-29 The hold is bounded, and the character gate exists (Dec 10)
The hold is bounded at 200 ms (40 hops at 256 samples, 48 kHz) and settles at the floor after that, with the counter reset the moment an estimate comes back at or above 70 Hz. Unbounded it would freeze the render while a genuinely sustained low note moved under it, which is a stuck character rather than a predictable one. Measured on all three clips it changes nothing (clip1 90.6 percent and 202.2 Hz, clip2 84.1 and 205.3, clip3 58.3 and 206.2), so the sub-floor runs in these clips are all shorter than 200 ms.

T1c, the gate main specified for a real low voice: the character the render is fed, defined as the octave the engine's track sits in (the only way the Cast can move while stage one holds one Cast for life), must be the same for at least 95 percent of voiced time, and every change must be carried by a run of at least 120 ms. A single frame or a run shorter than that which changes the character is a fail whatever parity says.

Result: clip1 one run, 100 percent, PASS. clip2 three runs, longest 52.8 percent of voiced time, no short runs, FAIL. clip3 eight runs, longest 34.3 percent, one run of 21 ms at 4.13 s, FAIL. So the gate agrees with the parity measurement about which clips are sound and puts a number on the thing main cares about: on his real low voice the character would change eight times in twenty seconds.

## D-30 Octave hysteresis, and what T1c says with it (Dec 10)
Main's rule: hysteresis on the octave decision only. The engine keeps a running octave index and the pitch the current octave is anchored to; a new octave is committed only after it has been held for 120 ms, and the pitch value itself passes through untouched, so intonation and contour are exactly what the tracker produced. Only a ratio near two counts as a candidate (above 1.7 or below 0.59), because ordinary intonation swings more than six semitones on clip1 and a plain six-semitone test moved the index with the contour: clip1 came out at 4 runs and 48 percent, and clip2 at 100 percent, before that was tightened.

T1c, with per-change durations: clip1 one run, 100 percent of voiced time, PASS. clip2 one run, 100 percent, PASS: the two octave changes that failed it before the hysteresis are absorbed, and the pitch value is unchanged (205.3 Hz median, 84.1 percent parity, exactly the pre-hysteresis numbers). clip3 eight runs, longest 30.3 percent, one run of 80 ms at 4.65 s, FAIL.

The 80 ms run is a real finding rather than a bug in the gate: the engine's hold counts its own pitch frames, and a frame can carry a pitch while its confidence is below the voicing threshold the gate uses, so a commit can land inside 80 ms of gate-voiced time. That is exactly the case main's rule calls a fail, and it is reported as one.

The gate counts voiced time per character and lets pauses carry no weight: a gap in the audio is not a change of character, so a segment continues across it and only a different octave index ends it.

## D-31 One definition of voiced on both sides of T1c (Dec 10)
The 80 ms run on clip3 was the gate and the engine disagreeing about what voiced means, the same class of error as the frame_f0 mix-up: the engine's 120 ms hold advanced on any frame carrying a pitch, including frames whose confidence was too low for the engine to call them voiced, while the gate counted voiced time only where the engine said voiced. Fixed at the definition, not the threshold: the hold now advances only on frames the engine calls voiced and resets otherwise.

T1c reports both numbers, engine-voiced and both-voiced (engine and reference), and passes or fails on the common one:

| clip | engine-voiced | both-voiced | verdict |
| --- | --- | --- | --- |
| 1 | 1 run, 100% | 1 run, 100% | PASS |
| 2 | 1 run, 100% | 1 run, 100% | PASS |
| 3 | 6 runs, 36.6% | 6 runs, 37.3% | FAIL |

The 80 ms run is gone under the common definition, which is what main predicted: it was the mismatch, not a flip. clip3 still fails, on the share rather than on short runs: six octave changes, every one of them carried by at least 120 ms, so every one of them is a real sustained change of character on his low voice.

Also recorded because it will come up again: a six-semitone jump test is the wrong rule for the octave index. Intonation on clip1 alone swings more than six semitones, so that test moved the index with the contour and put clip1 at 4 runs and 48 percent. The rule is a ratio near two (above 1.7 or below 0.59), and it is not to be replaced with a semitone threshold.

## D-32 The held octave is the anchor, and the margin is 2.5 (Dec 10)
With the running octave index stable, the engine now uses it as the anchor: a candidate exactly an octave away (ratio above 1.7 or below 0.59 of the held octave) has to beat the held octave on the spectral evidence by a wide margin before the pitch moves, and if it does not the pitch is folded back to the held octave. The margin is 2.5, picked by measurement on clip3:

| margin | T1c on clip3 | parity | median out |
| --- | --- | --- | --- |
| 1.2 | 60.9%, 4 runs | 60.2% | 207.3 |
| 1.8 | 80.0%, 3 runs | 62.8% | 208.2 |
| 2.0 | 81.2%, 3 runs | 63.5% | 208.5 |
| 2.5 | 100%, 1 run | 64.2% | 213.2 |

2.5 is the smallest margin on the sweep that removes every sustained octave change, and main's stated preference is a character that never changes over one that is occasionally more accurate. It is also the best parity clip3 has had, 64.2 percent, because the folded frames are frames the tracker was getting wrong.

Cost on the two good clips: clip1 parity 90.6 to 90.1 percent and median 202.2 to 202.0 Hz; clip2 parity 84.1 to 84.7 percent and median 205.3 Hz unchanged; both keep T1c at one run and 100 percent. clip1's 0.5 point is the frames at the anchor being folded, which is the mechanism working.

Open defect this exposes: clip3's median lands at 213.2 Hz, 2.4 percent above the top of the 199.8 to 208.3 band, while its character holds. That is not a character problem. The output pitch is 1.70 times 120 times (f0_m / m) to the 1.05, so a median 4.5 percent high means the track's own median sits 4.5 percent above its two-second reference, and the fixed 204 Hz target is being applied to a track whose median and reference disagree. That is the next thing to look at, separately from the octave work.

## D-33 The two-second reference is a median of the track, not of the raw estimates (Dec 10)
Main's call: normalise on the track's own median rather than the two-second reference, so the output median lands in the band by construction. The reference m is now a median of f0_m over two seconds instead of a median of the raw per-frame estimates. The output pitch is f0_ratio times F0_REF_SRC times (f0_m / m) ^ E, so while m was a median of the raw values and the octave anchor was folding some of those, the ratio was not centred on one and the output inherited the disagreement.

Effect: clip3's median 213.2 to 208.5 Hz, clip1 202.0 to 202.6, clip2 205.3 unchanged. T1c stays at one run and 100 percent on all three clips, and parity is unchanged on all three (90.1 / 84.7 / 64.2).

clip3 is still 0.2 Hz above the top of the band, 208.5 against 208.3. The cause first recorded here, that the median of a powered ratio is not the power of the median, was wrong: a monotone map commutes with the median, so the two are equal. D-34 has the measurement and the real location of the residual.

Also recorded for margin 2.5: it was chosen for character stability, and it happened to give clip3 its best parity as well. It is not a parity-chasing number and must not be read as one.

## D-34 The powered median is an identity, and clip3's residual is in the measurement (Dec 10)
Main's call: normalise with the same power the render uses, the median of f0_m ^ 1.05 over the window, so the band stops being a fiction. It is now in the code, in `render`, as one `powf` on the reference rather than one per history entry.

It cannot move the median. For any monotone map, median(v ^ E) equals median(v) ^ E exactly, and the measurement agrees: on clip3's 1078 voiced hops the median of the ratio raised to 1.05 is 1.005349 and the median of the ratio raised to 1.05 is 1.005349. Same number. The change is kept because it is the right form, not because it changed anything, and the gate numbers after it are identical to before it: median out 202.6 / 205.3 / 208.5, T1c one run and 100 percent on all three, parity 90.1 / 84.7 / 64.2.

Where clip3's residual actually is. Reconstructing the render from the per-hop dump, f0_out = 204 * (f0_m / m) ^ 1.05 with the clamp, the engine's own median rendered pitch is 202.5 Hz on clip1, 205.6 on clip2 and 205.0 on clip3, and the 30 ms smoother moves those to 202.4, 204.5 and 204.5 (it lowers, it does not raise, so it is not the cause either). The gate reads 202.6, 205.3 and 208.5 off the rendered audio. clip1 and clip2 agree to within 0.3 Hz; clip3 is read 3.5 Hz high. So on the engine's side clip3's median is inside the band already, and the 0.2 Hz that remains is a property of how the output is measured on that clip, not of the normalisation and not of the exponent.

Next step for that, not done here: print the output tracker's per-frame reading next to the engine's rendered pitch for the same hop, which needs one accessor and one gate line, and settles whether the output tracker reads clip3's rendered audio high. Until that is done the clip3 median should be read as a measurement question, and the band is not moved either way.

## D-35 The settled gates run in CI (Dec 10)
Main's call: T1c, the 70 Hz floor and the shared voicing definition are decided, so they run on every CI build instead of living behind `#[ignore]`. They are a new test, `casting_settled_gates`, on synthetic input only, so it costs half a second and needs no recordings. T1b parity and T0b envelope stay informational and inside the ignored suite.

What it asserts: silence is never voiced; no voiced hop has a silent 40 ms window (windowed, because the analysis window reaches 21 ms back and the tail of a syllable is legitimately still voiced); every voiced hop carries a pitch; the voiced set covers at least 90 percent of the energy-voiced hops; no voiced pitch is ever below 70 Hz, including on a 60 Hz tone; the hold resets as soon as an estimate at or above the floor returns; and the octave index is one value for a whole voiced track with no run under 120 ms.

Not covered, and stated so nobody reads the green as more than it is: the settle-at-floor half of the hold needs a real estimate between 50 and 70 Hz, which the synthetic sources do not produce (a pure 60 Hz tone is tracked at 138.7 Hz by the 40 ms window, and a 55 Hz pulse train through the resonators goes unvoiced). That path is exercised by clip3 in the ignored suite.

## D-36 Where the envelope error is not (Dec 10)
Per-hop instrumentation, zero runtime cost, dump only: partial count, the amplitude sum the trim promised, the realised pre-trim hop RMS, the input RMS and the gain. Measured on the three clips, over voiced hops.

The trim is not being fed a lie by phase coherence: realised against promised is small, p50 -0.03 dB on all three clips, SD 0.44 / 0.71 / 0.84 dB. So the harmonic sum is landing at the level its amplitudes promise, and partials cancelling each other is not the cause.

What is large is the trim's own per-hop result: output over input on the same hop has SD 3.34 / 2.80 / 2.68 dB, with p5 at -3.8 / -4.1 / -6.2 and p95 at +7.9 / +5.3 / +4.3 dB. The gain moves 2 to 3 dB between neighbouring hops at the 95th percentile. The 20 ms block error is what survives averaging that, which is why it is smaller (1.4 to 2.0 dB) than the hop scatter. So the envelope error is the trim chasing a level that moves faster than its 10 ms smoother, not the render's spectral shape.

The earlier sweep already recorded that removing the smoothing makes the block figure worse (2.05 dB instantaneous against 1.83 at 10 ms), so a faster trim is not the fix. Not implemented, per main: a realised-RMS trim would overdrive the first 100 ms after every re-anchor, and the cost is not worth a tail nobody has heard.

## D-37 One tracker for the printed number and the judged one (Dec 10)
Main's call: the T1 median line must not print a statistic from a different tracker than the one the gate judges with. It now reads the output with `f0_full_hop`, the full-rate YIN the parity gate uses, on that function's own 60 ms window, and the decimated read is printed beside it for continuity.

The measurement: the two trackers agree on all three clips. 202.6 and 202.6, 205.3 and 205.3, 208.5 and 208.5. So clip3's 208.5 was never a decimated-tracker artefact, and the parent's suspicion was worth testing even though it did not change the number.

What it does establish: the residual is a window and statistic effect on a fast-moving low voice, not a tracker difference. A 120 ms window on the same audio reads 215.7 on clip3, a 60 ms window reads 208.5, and the engine's own promised pitch, reconstructed per hop from the dump, is 205.0 with the per-hop read of the rendered audio tracking it at a median ratio of 1.0016. Longer windows smear a moving pitch upward on this clip. The band has not been moved and this line stays a gate.

Also in this commit, and found by writing the unit test main asked for: the bounded hold did not settle. When the 200 ms ran out the code output the floor and cleared the hold counter, so the next sub-floor frame started holding the last stable pitch again and the output alternated between the last stable pitch and the floor every 200 ms. `floor_hold` is now a pure function, unit-tested against estimate sequences: hold for exactly `HOLD_HOPS`, settle at the floor and stay there, reset the moment an estimate at or above the floor arrives, pass unvoiced frames through untouched, and settle at the floor when a voice starts below it with nothing to hold. The engine's numbers on all three clips are unchanged by the fix (T1c one run and 100 percent, parity 90.1 / 84.7 / 64.2, medians as above), which says the cycling was rare on these clips and real on a sustained low note.
