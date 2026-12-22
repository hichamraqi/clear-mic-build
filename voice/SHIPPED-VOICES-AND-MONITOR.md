# Shipped open-licence voices, self-monitoring and UI plan (v35, draft)

Status: plan only. Nothing here is built or heard yet. Unverified on real Windows.

## 1. Open-licence voices to ship (T0)

Rule: ship only voices with a clear licence for the weights and the training data, plus attribution. No real-person or celebrity voices without the speaker's explicit permission. The Layla voice (voice/models/voice-profile) is an open Arabic recording by a speaker who gave permission for its use in Clear Mic (confirmed by the owner on 2026-12-08); voice assets are distributed separately and are not part of the open source.

Lead found (not yet downloaded or listened to):
- `Nekochu/RVC-VCTK_Voice-sample` on Hugging Face. Model card tags apache-2.0, trained with RVC WebUI (250 epochs) on the VCTK corpus, grouped by speaker. Source: https://huggingface.co/Nekochu/RVC-VCTK_Voice-sample
- VCTK itself is released by the University of Edinburgh under CC BY 4.0 (to confirm from the corpus page at download time, and record the exact text in LICENSES.txt).
- Weakness: VCTK readers speak English. Arabic quality of any RVC voice is decided by the content encoder, so every voice still needs the Arabic listening test (E0) before it ships. If the Arabic test fails, say so; do not ship it as "good with Arabic".

Checks before a voice goes in a pack:
1. Licence of weights file, training data and any bundled index file, copied into `LICENSES.txt` with the source URL and the date checked.
2. `CONSENT.txt` filled from the corpus licence (speakers agreed to open release) or a written release.
3. SHA-256 for every file in `pack.json`.
4. At least 6 voices (male, female, low and high pitch) as the v35 spec asks. If fewer pass, ship fewer and say how many.

Superseded again 2026-12-08: the Layla voice (voice/models/voice-profile, Git LFS) is an open Arabic recording used with the speaker's permission. Voice assets are distributed separately, are not part of the open source, and stay out of the public mirror (see scripts/sync-mirror.sh). Models trained on anyone's clip without permission stay out. The pretrained base licence is recorded in the pack's LICENSES.txt (Applio / RVC v2 40 kHz pretrained files: MIT per the Applio model metadata, training data CSTR VCTK under CC BY 4.0; read from the metadata only, not legally reviewed).

## 2. Isolation between the two paths (no shared state)

- The hum filter path (current DSP, frozen) is untouched. Voice changer off means bit-identical output; the existing parity test (`voice_parity.rs`) stays the guard.
- The converter runs as its own stage object with its own buffers, own thread, own ring buffers and own limiter. It shares no mutable state with the hum filter, and no state between voices: each pack load creates a fresh engine, and switching drops the old one.
- Data crosses only through one-way, fixed-size sample queues. No shared globals, no shared lock on the audio thread.
- If the converter falls behind, the session stops with a message (VOICE-PACK.md rule 7). It never passes the raw microphone silently.
- Tests to add: (a) bit-identical output with converter off; (b) the converter's state never changes the hum filter's output samples when the hum filter is on and the converter is off; (c) two packs loaded in sequence give the same output as a fresh process for the second one.

## 3. Self-monitoring (hear your converted voice while speaking)

- Reuse the existing `MonitorMixer` idea in `app/src/music.rs` (own level, own limiter, headphones only, refuses virtual cables). The converted-voice monitor is a separate instance, not the music one.
- Off by default. Own on/off and own level control. Never routed to the call output, only to the chosen headphones.
- Start refuses if the headphones device is not found exactly once or is a virtual cable, same as the music monitor, with a spoken-friendly status line.
- Feedback guard: warn in plain text that speakers cause a loop; headphones required.
- Latency shown in the status line. Unverified on real Windows until the author's hardware tests.

## 4. UI: not crowded, screen-reader first

- Voice changer lives on its own page, reached by one button "Voice changer" on the main page. The main page gains nothing else.
- Page sections open on demand (disclosure buttons with expanded/collapsed state exposed to NVDA): "Choose a voice", "Self-monitoring", "Voice details and licence", "Advanced".
- Every control has an accessible name and a keyboard path; Tab order follows the visual order via `navigation.rs`; Esc returns to the main page; a status line is a live region.
- Voice list: a list box with the voice name, language tested and licence in the item text, so NVDA reads them together.
- NVDA manual test script to write with the build (release blocker).

## 5. Next steps (in order)

1. Download the lead voices on the Linux box, record licence text, listen to Arabic samples (numbers only in the repo, no audio).
2. Pack builder script and pack.json for each voice that passes.
3. Converter stage skeleton behind a feature flag, default off, with the isolation tests above.
4. Monitor stage and UI page, with preview-only checks on Linux and the NVDA script for Windows.
