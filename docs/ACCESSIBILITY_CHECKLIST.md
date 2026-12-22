# Clear Mic: accessibility checklist (checked against real UI, branch voice-ui, Dec 8)

Source: UI-side answers (app/src/bin/win/mod.rs, voice_page.rs; plain Win32 in Rust via windows-sys, controls made in code). Tester: NVDA on, monitor off.
Status key: "reported" = from the UI side, needs a real NVDA check. All Win32 behaviour is unverified on a real PC (no Windows validation exists yet).

## 1. Existing behaviour to verify on a real PC
Main window Tab order (reported): Microphone input combo, Virtual route combo, Gain readout + Increase/Lower/Zero, Start, Stop, Refresh devices, Delete logs, Status edit, Export diagnostics, Start with Windows checkbox, Music on/off checkbox, Music cable combo, Headphone monitor combo, Call music level combo, Headphone music level combo, Ducking checkbox, Voice changer button.
Voice page order (reported): "Choose a voice" button, Voice list, "Self-monitoring" button, Monitor checkbox, Headphones device combo, Monitor volume combo, "Voice details and licence" button, Details edit, "Advanced" button, Monitor buffer combo, Apply, Close, page status edit. Esc closes the page.
For each control check: NVDA reads a name that says what it is for (combos and the Gain readout are the likely weak spots: a label must precede them), role, and value/state.
- V1 Tab reaches every control above in that order, including Voice changer button and Start with Windows (fixed in commit 968dc58, confirm on Windows). Shift+Tab reverses.
- V2 No keyboard trap; Esc closes the Voice page and focus returns to the Voice changer button.
- V3 Hidden section controls are skipped; opening a section by Enter/Space announces it expanded (or at least moves to its first control).
- V4 Second launch: running copy appears, focus lands on Stop (running) or Start (stopped), NVDA reads it.
- V5 Checkboxes read checked / not checked (Music, Ducking, Monitor, Start with Windows).
- V6 Voice list reads each voice name; Details edit reads licence and attribution when focused.
- V7 Status edit is focusable and NVDA can read its whole text.

## 2. Implemented by voice-ui (commit 29daef3), all UNVERIFIED on real Windows/NVDA
- I1 Labels: every COMBOBOX, LISTBOX and EDIT is created right after its own STATIC label (with & mnemonic), on both pages. Verify NVDA reads that label as the name for each.
- I2 Gain readout: focusable read-only EDIT "Gain boost (extra; original is 0 dB)" between Virtual route and Increase. Text like "0 dB extra, original +3 dB". Verify read on focus and after Increase/Lower/Zero (1 dB steps).
- I3 Sections: button text carries state ("Open section: ..." / "Close section: ..."). Verify NVDA reads it and the text flips after pressing.
- I4 Speech: win/announce.rs loads nvdaControllerClient64.dll at runtime (silent fallback). Verify status changes are spoken while focus stays on Start/Stop, including Started, Stopped and the safety stop. Per-second progress line is intentionally not spoken. Page status line ("Applied: <voice>. Monitor: off.") spoken too.
- I5 Cue beeps: device order is voice monitor device, then music headphone monitor, else MessageBeep on the default device. Verify beeps are heard in the headphones and NOT in the call partner's audio / cable capture.
- I6 Self-monitor validation refuses no device, virtual-cable-looking names, and the call route. Verify those choices are rejected with a clear message. Self-monitor does not open a device yet (engine wiring pending), so it cannot be heard today.

## 2b. Open risks and remaining gaps
R1 (high) The NVDA client dll must be found by LoadLibrary. PARTLY FIXED: the app says so in the Status box at startup when the dll is missing, and BUILD-WINDOWS.md lists the dll as a packaging step. Original finding: NVDA does not put nvdaControllerClient64.dll on the system path. If it is not next to clear-mic.exe, speech silently never happens and G1 is back. Ship the dll beside the exe (it is from the NVDA project, LGPL-2.1, compatible with the project licence; check the licence text and attribution) or add a startup check that says in the Status box "Speech helper not found, read Status box manually". Verify on real PC with and without the dll.
R2 (high) MessageBeep fallback uses the default Windows device. PARTLY FIXED (announce.rs, unverified): the fallback is skipped when every waveOut output looks like a virtual cable (the only certainly-dangerous case waveOut can detect). waveOut cannot name the default device, so a hand-picked cable default with real outputs present is still possible; the guide tells the user never to make the cable default. Verify on real PC.
R3 (med) Only 32-bit/64-bit match: the exe is 64-bit, so the 64-bit dll is right; confirm the target is x86_64.
R4 (med) Safety stop must interrupt NVDA speech queue. IMPLEMENTED (announce.rs, unverified): status texts starting "Stopped:" or "Processing overload" call nvdaController_cancelSpeech before speakText; everything else queues normally. Verify the overload test is spoken immediately while NVDA is reading.
R5 (low) Global start/stop hotkey (RegisterHotKey, default Ctrl+Alt+M) still not built. Optional.
R6 (low) Tray balloon only when hidden; add speech through the announce helper on state change while hidden.
R7 (low) Announce results of Export diagnostics and Delete logs; confirm before delete.
R8 (low) UIA notifications are an alternative if the dll route is unwanted, but windows-sys UIA features are not in Cargo.toml yet; more work, lower priority.

## 3. Not applicable (earlier draft items that describe features that do not exist)
Preview button, "Settings saved" announcement, Fast quality mode, Restart engine, installer. Removed. Voice engine is not built yet: the Voice page must say so plainly if no engine is present.

## 4. Manual NVDA script (15 min)
1. Launch. Tab through everything once; note any control read with no meaningful name.
2. Pick mic and virtual route with arrows; value read back.
3. Start. Without moving focus, does NVDA say "Started"? (Verify I4. Run once with the dll beside the exe and once without, R1.) Listen for the headset cue.
4. Move to Status edit; read the last line.
5. Stop. Same check.
6. Open Voice changer: sections, voice list, details, Apply, Close, Esc.
7. Hide to tray, launch a second copy; check focus and speech.
8. Overload test (see slice 1): safety stop must be spoken and beeped in the headphones without moving focus, and the call side must hear nothing.
- M1 Music cable refusal: with VB-CABLE as the route, choosing "CABLE In 16ch" or "CABLE Input" as the music cable must refuse and NVDA must read why (same cable, needs a second product such as VB-Audio HiFi Cable). Music needs a second independent cable; the 16ch pin does not count. Unverified on Windows.
- M2 Voicemeeter music: Music cable = Voicemeeter AUX Input with bus B2 on its strip starts music; plain Voicemeeter Input is refused with NoCapturePair text; Voicemeeter as headphone monitor is refused. Unverified on Windows.
