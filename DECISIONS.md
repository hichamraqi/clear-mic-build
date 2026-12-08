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
