# Clear Mic

Windows app (Rust) that cleans the microphone with built-in noise reduction and sends the result to an already-installed virtual cable that a call app uses as its microphone. Optional: play music from a second virtual cable into the call, hear it in headphones, and change the pitch of your voice while you talk.

No telemetry, no audio written to disk, no admin rights. Starting a session is always a manual action. The only network use is the "Check for updates" button: it runs only when you press it, it downloads only the app update itself, and nothing else connects.

Voice pitch: optional, off by default, -4 to +4 semitones, changeable while a session runs. Off is bit-identical to the microphone. Self-monitor: optional, off by default, plays the processed voice in headphones only, refuses a cable or the call route so it can never feed back into the call.

## Build

Windows build recipe (cross-build from Linux, compile-checked only here): see BUILD-WINDOWS.md.

Host tests (no audio devices needed):

    cd app
    cargo test --lib
    cargo test --test voice_parity
    cargo clippy --no-deps --all-targets -- -D warnings

Windows compile check:

    cargo check --target x86_64-pc-windows-gnu --bin clear-mic

Self-test (no audio devices; prints one JSON object; exit code 0 only when every check passes):

    clear-mic --selftest

Analyze a saved session log (plain summary; works on any platform):

    clear-mic --analyze-log <file>
    clear-mic --analyze-log-ar <file>     (same summary in Arabic, with a plain explanation of the stop code)

Lint allow-list for legacy items: docs/lint-allow-list.md. Log format: docs/log-schema.md.

## Reason codes

When a session stops by itself, the status box shows the reason and a code in the form `[R-nn]`. Codes are stable: they are never renumbered, and a test fails if one changes.

| Code | Name in code | Meaning |
| --- | --- | --- |
| 10 | CaptureBacklog | Microphone frames piled up (the 16-frame capture ring is full); the session stops rather than skip audio |
| 11 | CaptureStorm | Fourth safe reset inside 30 seconds; the microphone is not keeping up |
| 12 | OutputBacklog | The virtual output took no audio for 100 packets in a row (about one second); the session stops rather than dropping audio longer |
| 13 | DeviceRemoved | A microphone or output device in use was removed or a WinMM call returned an error; the session stops cleanly and can be started again |
| 14 | StartupOpen | The microphone or the virtual route could not be opened when the session started; no audio was captured |

Codes 10, 11, 12, 13 and 14 can happen today: 13 when the microphone in use stops delivering audio or a Windows audio call fails, and 14 when the microphone or the route could not be opened at Start, so no audio was captured. Short skip runs (under 100 packets, about one second) are only counted and logged; each run is written to the log as a skip-run event with its start time, length and queue levels. More codes are added as the stability work continues. Each new code must be added here and in the test.

## Diagnostics guide

- Logs are written to the app's local data folder, in the Clear Mic diagnostics subfolder. They never contain audio.
- Export diagnostics makes a copy you can send to the developer. Nothing is uploaded by the app.
- Delete logs removes them. It is disabled while a session runs.
- To check a log yourself: `clear-mic --analyze-log <file>`.

## Release checklist

1. `cargo test --lib`, `cargo test --test voice_parity` and the clippy command above all pass.
2. `clear-mic --selftest` passes on the built exe.
3. The voice parity test still shows the same fingerprint (music off must not change the voice).
4. Manual NVDA script below run on a real Windows machine; results written in the release notes.
5. REPORT.md lists anything not verified on real Windows.

## NVDA manual test script

Run on real Windows with NVDA on. Keep NVDA speech on; each step says what NVDA should say.

1. Start the app. Tab reaches, in order: Microphone input, Route, Gain boost controls, Start, Stop, Refresh devices, Delete logs, Export diagnostics, Start with Windows, music controls, Status. Each name is read out.
2. Choose a microphone and a route. Press Start. Status says the session started. Press Stop; NVDA reports the session ended.
3. Gain: press Increase; NVDA reads the new value in dB. Press Zero; it reads 0 dB extra.
4. Start with Windows: press Space on the checkbox; NVDA says checked. Press again; NVDA says not checked. Check the status line after each change.
5. Music: Tab to "Play music into the call route", press Space; NVDA says checked. Choose a music cable. Leave headphone monitor Off for the first test. Set both level boxes with the arrow keys; NVDA reads each value in dB.
6. Press Start; the confirmation says music is on with the cable names and levels. Press OK. Make a 30-second test call or recording: music is heard, voice is not cut.
7. Refusal test: choose the same cable (or VB-CABLE "CABLE In 16ch" while VB-CABLE is the route, which is the same cable) for music and voice. Start must refuse, say that music did not start, and voice keeps running.
8. Tray: minimize the window; it goes to the tray. Windows+B reaches the tray icon. Open it from the tray and check the window comes back.
9. Export diagnostics: NVDA reads the status with the file location. Nothing is uploaded. Open the ZIP: it must contain SUMMARY.md (English and Arabic) and session.jsonl.
10. Pitch page: Tab to "Change my voice pitch", press Enter. The page opens on "Change my voice (off = your normal voice)", unchecked. Tab reaches the pitch list ("Pitch in semitones, -4 to +4", NVDA reads the value), "Reset to no change", "Close", and the status box. Check the box, set -4, press Esc: focus returns to the button and the choice is kept. Start a session, then change the pitch to +4 with the session running: the status must say the pitch changed and the voice must keep flowing without a Stop. Set it back to 0 and uncheck: the sound must be the plain microphone again. UNVERIFIED on real Windows.
11. Self-monitor: with a session running, Tab to "Self-monitor: hear my processed voice in headphones" and press Space. Status must say the monitor started on the chosen device, and your own voice is heard in the headphones only. Press Space again: the monitor stops and the session keeps running. Try to pick a virtual cable as the self-monitor device: it must be refused with a reason. Choose speakers instead of headphones: the status must carry the headphones warning. UNVERIFIED on real Windows.

12. Bypass: with a session running, Tab to "Bypass the filter: my voice goes to the cable unfiltered, with the app's level matching and limiter still in the path" and press Space. NVDA must say the voice is going to the route unfiltered, the microphone must stay open (no device closed, no Stop), and the call must hear the unprocessed voice with the app's level matching and limiter still in the path. Switch it on and off in the middle of a word: neither way may click (both are a 12 ms fade), and the voice must not jump forward or back in time. Press Space again: the filter is back and the call hears the processed voice. The checkbox must never be greyed out while a session runs. UNVERIFIED on real Windows.

13. Unplug the microphone during a session. The session must stop by itself and the status must say a device was removed (R-13). Start again with the mic plugged in; it must work.
14. Timing switches (run only as part of the final combined test, see docs/stall-experiments.md): start the app normally, then with `--no-timer-resolution`, `--no-power-throttle-optout`, `--no-event-capture` and `--mmcss-pro-audio` one at a time. In every case the window, NVDA speech and Start/Stop must behave the same. Run `clear-mic --analyze-log-ar` on the newest file in `%LOCALAPPDATA%\ClearMic\sessions` and compare stalls between runs.

## Unverified on real Windows

See REPORT.md, section "Unverified on real Windows".

## Accessibility
Clear Mic is used with NVDA and the keyboard only. The UI is plain Win32: every list, edit and combo follows its own text label, section buttons say open/closed, and a shared Tab-order list is tested. Status is spoken through NVDA's controller client (win/announce.rs, loads nvdaControllerClient64.dll at runtime, place it next to the exe) and shown in a focusable box. Start, stop and safety-stop beeps go to the headphones only, never to the virtual cable. Real-PC NVDA verification steps and open risks are in docs/ACCESSIBILITY_CHECKLIST.md. User help: docs/USER_GUIDE.md.
