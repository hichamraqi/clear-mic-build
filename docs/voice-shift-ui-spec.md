# Light build: pitch and formant controls, accessibility and Arabic settings spec

Status: spec only. `app/src/dsp_shift.rs` (6bede14) is a pure DSP module and is not wired into the UI or audio path yet, so there is nothing to test with NVDA yet. Everything below is verified by reading code, not by running Windows or NVDA.

## Review of dsp_shift.rs for the UI
- `Params{pitch,formant}` are ratios, default 1.0, clamped 0.7 to 1.4. `is_bypass()` is true when both are within 0.001 of 1.0. The UI must never show raw ratios to the user. Show semitones for pitch and a percent for formant (below).
- Bypass: the commit says bypass is bit-identical. The wiring must skip the Shifter entirely when both knobs are at the middle, so the "features off means bit-identical" rule holds by construction, not by test alone.
- Latency is 24 ms plus buffering. Show this in the details text, not in the label.
- Two tests are `#[ignore]`d (pitch down gives a 90 Hz artifact, formant shifts F0 about 7%). Until fixed, the UI must not promise "pitch down" or "independent formant". Ship the page only with the ranges that pass, or mark it "experimental" in the status text.
- `set_params` while audio runs: it must be called from the audio thread between chunks (or through an atomic hand-off), and a parameter change must not click. Check this before wiring; it is not covered by a test.

## Control pattern (matches the existing voice page)
The existing page uses a STATIC label with a mnemonic placed directly before each control in tab order, and COMBOBOX drop-downs (CBS_DROPDOWNLIST) for values, plus `announce::speak` for status. Follow it:
- Use drop-downs with fixed steps, not trackbars. NVDA reads a combo as "label, value, combo box" and arrow keys change and speak the value. A trackbar reads only a percent unless a custom accessible value is supplied, which this code base has none of.
- One STATIC label before each control, label text ends with a colon, unique mnemonic letters not used elsewhere on the page (existing: V, Q, B, H, D, A, C).
- Changes apply on Apply (as the page does today), then speak the new state with `status()`. Do not apply on every arrow press.
- Esc closes the page, Tab order = top to bottom as listed.

## Controls, in tab order (English / Arabic)
| # | Control | English label | Arabic label | Values |
|---|---|---|---|---|
| 1 | Checkbox | `&Change my pitch and voice size (off by default)` | `&تغيير طبقة الصوت وحجمه (متوقف افتراضيا)` | off = bit-identical normal voice |
| 2 | Combo | `&Pitch:` | `&طبقة الصوت:` | -6, -4, -2, 0 (normal), +2, +4, +6 semitones. Labels: `2 lower`, `Normal`, `2 higher`. Arabic: `أخفض بنصفين`, `عادي`, `أعلى بنصفين` |
| 3 | Combo | `Voice si&ze (formant):` | `&حجم الصوت (الرنين):` | Bigger person 15%, 10%, 5%, Normal, Smaller person 5%, 10%, 15%. Arabic: `شخص أكبر ١٠٪`, `عادي`, `شخص أصغر ١٠٪` |
| 4 | Button | `&Apply` | `&تطبيق` | default button |
| 5 | Button | `&Reset to normal` | `&إعادة إلى العادي` | sets 1, 2, 3 to off and normal |
| 6 | Button | `&Close (Esc)` | `إغلاق (Esc)` | |
| 7 | Read-only edit | `Status (read-only):` | `الحالة (للقراءة فقط):` | see spoken messages |

Mapping: pitch ratio = 2^(semitones/12). Formant ratio = 1 / (1 + percent/100) for bigger, 1 + percent/100 for smaller. Both stay inside 0.7 to 1.4 by construction (+6 semitones = 1.41, so cap the top step at +5, or the clamp silently changes it; decide before building: use -5..+5 in steps of 1 to be safe).

Mnemonic letters in Arabic: Windows only honours `&` on a letter that is on the active keyboard layout, so Arabic mnemonics need the Arabic layout. Keep the English letters as the documented keys in `USER_GUIDE` and treat the Arabic ones as a convenience.

## Spoken status (also shown in the status edit; each ends with a period)
- On: `Voice change is on. Pitch normal. Voice size normal.` / `تغيير الصوت يعمل. الطبقة عادية. الحجم عادي.`
- With values: `Pitch 2 higher. Voice size 10 percent smaller.` / `الطبقة أعلى بنصفين. الحجم أصغر ١٠٪.`
- Off: `Voice change is off. Your normal voice is used.` / `تغيير الصوت متوقف. يُستخدم صوتك العادي.`
- Reset: `Back to normal. Voice change is off.` / `عاد كل شيء إلى العادي. تغيير الصوت متوقف.`
- Not ready (ignored-test ranges or Shifter failure): `This setting is not available yet. Nothing was changed.` Never fall back silently, never use the raw mic as a substitute for a failed stage; the session stops with a message, as the voice stage does now.
- Use the same `status()` helper as the voice page, so the message goes to both the edit and NVDA.

## Settings file (extends settings.txt)
Add `shift_on=0|1`, `pitch_steps=-6..6`, `formant_steps=-3..3`. Bad or missing values fall back to off and 0. Restore on start like the other choices. Auto-start must not enable a shift the user turned off.

## Checks for a real Windows and NVDA run (unverified)
1. Tab through: each control is announced with its label, then its value.
2. Arrow keys in a combo speak each value.
3. Apply speaks the status text once.
4. Off gives output identical to the build without the stage.
5. Arabic labels read correctly with an Arabic NVDA voice and a mixed English/Arabic line (the `(Esc)` suffix) does not scramble.
6. A pitch change during a call causes no click.

## Change, December 9 (after real-stage measurement)
- Pitch list is -4..+4 semitones, step 1 (measured Arabic CER: -4 0.112, +4 0.145, -8 0.200, +8 0.358 against a 0.100 source).
- The formant control is hidden and its stored value stays neutral (0): on the real stage it moved the envelope by a factor of 0.95-1.0, failing the 3 percent tolerance at every setting, while costing Arabic accuracy. The DSP formant code stays in dsp_voice.rs for later.
- Status text is "Voice changer on: pitch plus 3 semitones." The formant part is gone with the control.
