# Clear Mic session log, schema version 2

This file describes the diagnostic log that Clear Mic writes while a session runs.
The machine-readable version is `docs/log-schema.json`. The code that writes and checks
records is `app/src/session_log.rs`; a test fails if this file or the JSON file falls out of step with it.

## What is recorded, and what is never recorded

- Timings, counts, device and session states, stop codes and short text labels.
- Never audio samples, never song or call content, never passwords or tokens.
- Music from a chosen cable is never recorded or saved.

## Files and folders

- One file per session: `session-<UTC time>-<id>.jsonl`, where `<UTC time>` is `yyyymmddTHHMMSSZ`.
- A session that ends abnormally (stop with an error code, or a crash that leaves a torn tail) is also copied to `errors/error-<same name>.jsonl`.
- A session that recorded a stop code, a stall, a skipped render packet or a dropped voice chunk gets a `<name>.jsonl.keep` marker next to it. Marked sessions and error files are never deleted automatically; the owner removes them with the Delete logs action.
- No session is deleted for being old: the whole history is kept until the folder passes the 100 MB global cap, and only then is the oldest unmarked session deleted first.
- Every exit path writes a terminal record: `stop` plus `session_end` with `outcome` = `stopped` (the member pressed Stop), `ended` (the session ended before any audio without a member stop request, so the engine's own arming guard set the stop flag), `closed` (the window was closed), `error`, or `aborted` (the process left without a clean stop, written by the log's own drop).
- Per-session cap: 20 MB. Above it the session switches to coarse mode: only events, stalls, terminal records and every tenth heartbeat are kept. A `rate_change` record says so, and `session_end.skipped_records` counts what was left out.

## Format

- One JSON object per line (JSON Lines), UTF-8, LF line ends.
- Every line ends with a checksum field `crc`: the CRC-32 (IEEE) of the text before `,"crc"`, written as eight lowercase hex digits.
- `v` is the schema version. This file describes version 2. Readers refuse other versions.
- `seq` starts at 1 and rises by one for every record written. `t_ns` is nanoseconds since the session began and never goes backwards. `tid` is the number of the thread that produced the record.
- Unknown record types and unknown fields are errors. Missing fields and wrong value types are errors.
- A bad last line is a torn tail (power cut or full disk). The analyzer ignores it and says so. A bad line in the middle is corruption and the file is reported as damaged.

## Common fields (every record)

`v`, `seq`, `t_ns`, `tid`, `type`, `crc`

## Record types

### `session_begin`
First record. Fields: `utc_ms`, `build`, `commit`, `exe_sha256`, `model_sha256`, `flags`, `config`, `system`.
`commit` is the sha the CI stamped into the build (`<run id>-<sha>`); `exe_sha256` is the SHA-256 of the running executable, so a log names the exact binary that wrote it; `model_sha256` is empty when the build carries no model file.

### `heartbeat`
Written once per 100 processed frames, i.e. once per second of audio, so the beat follows the audio clock rather than the wall clock. Fields: `frames`, `cap_now`, `cap_max`, `render_bytes`, `render_pkts`, `ppm`, `cpu_audio_us`, `delay_samples`, `pf_delta`, `handles`, `threads`, `ws_bytes`, `skips`, `resets`, `fg`.

- `ppm` is the measured difference between the audio clock and the app clock (positive: the audio clock is slower), never the clock corrector's clamped output: a clamped value reads as a constant and hides the real figure.
- `delay_samples` is the queue depth the clock loop actually steered on: the driver's blocks plus the software packet queue, in samples. One render block is 480 samples (10 ms), so 2880 is 60 ms.
- `cpu_audio_us` is the audio thread's own CPU time over the last second, from GetThreadTimes.
- `handles`, `threads` and `ws_bytes` are this process's handle count, thread count and working-set size. They are counts and sizes only, never a name or an identifier; 0 means the call failed, not that the process has none.
- `fg` is a coarse class: `own` when this app's window is in the foreground, `other` when another window is, `none` when no window is. It never carries an application name or a window title.

A corrector sitting on its limit is recorded as event 14 with the measured drift and once as a `status_note`. A correction pinned for thirty seconds while the device refuses the 30 ms target makes the loop learn the depth the device actually holds (bounded to 3-8 blocks, once per session), and that decision is a `status_note` too.

### `frame`
One processed 10 ms frame. Fields: `frame`, `total_us`, `model_us`, `clock_us`, `render_us`, `requeue_us`, `other_us`, `cap_before`, `cap_after`, `rq_bytes`, `thread_dt_us`, `pf_delta`.
Normal sessions do not write every frame. Frames are kept in memory (the flight recorder, the last 60 seconds at 100 frames per second) and written only when an error or a stall dump is made.

### `stall`
A frame that took much longer than its budget. Fields: `frame`, `wall_us`, `total_us`, `model_us`, `clock_us`, `render_us`, `requeue_us`, `cap_before`, `cap_after`, `rq_pkts`, `thread_dt_us`, `pf_delta`, `timer_100ns`, `fg`.

### `event`
Something that happened. Fields: `code`, `value`, `text`. `code` is one of the event codes below; `value` is a small signed number for that event; `text` is a short label.

Event codes (part of the file format; never renumbered):
1 `foreground_change`, 2 `device_change`, 3 `power`, 4 `session_lock`, 5 `display_change`, 6 `tray`, 7 `user_action`, 8 `safe_reset`, 9 `skip_run`, 10 `music`, 11 `device_removed`, 12 `restart`, 13 `queue_warn` (the audio queue grew past the safe line learned from this machine, or the capture ring reached its edge and the oldest frames were discarded), 14 `clock_drift` (the audio clock and the app clock differ by more than 1000 ppm), 15 `exit_reason` (how the process left the session), 16 `clock_limit` (the clock corrector reached its limit; `value` is the correction in ppm, and the measured drift is in the heartbeat).

### `rate_change`
Written when the session switches to coarse recording, or when the rate changes. Fields: `per_s` (records per second allowed now), `reason`.

### `voice`
Voice-changer instrumentation, written about once a second while the changer is on. Levels are per-second aggregates (RMS and peak x1e6), never audio samples. Fields: `frames`, `gate_permille` (gate gain x1000), `gate_open`, `gate_floor_e6` (tracked noise floor), `gate_rms_e6` (last input-frame RMS the gate saw), `raw_rms_e6`, `raw_peak_e6` (microphone input), `den_rms_e6`, `den_peak_e6` (voice-path input, post-denoise when denoise is on), `cin_rms_e6`, `cin_peak_e6` (converter input), `cout_rms_e6`, `cout_peak_e6` (converter output before the gate), `out_rms_e6`, `out_peak_e6` (final render frame after the voice path), `chunks`, `late`, `starves`, `alive`, `warming`, `in_drop`, `out_drop`, `vq_samples` (converted-audio queue), `inq_samples`, `outq_samples` (worker ring depths).

### `status_note`
The voice status note text, written when it changes, so the log carries what the screen line says even when a screen reader cannot catch it in time. Field: `text`.

### `log_dropped`
Written after records were dropped because the writer could not keep up. Field: `count` (how many were dropped since the last note). The audio side never waits for the disk, so this is how a gap shows.

### `stop`
`stage` says where the session ended: `start` when it never reached a frame (see code 14), `run` when it stopped while audio was flowing, `none` for a normal stop by the member.
Terminal record for a stop. Fields: `code`, `text`, `stage`, `first_error`, `teardown_error`, `frames`, `resets`, `skips`, `restart`.
`text` for an error record always names the failure: the stable stop reason when the message carries one, followed by the engine's own words (the call that failed, the device and the Windows audio code), cut to 400 characters. A record that says only "Stopped on an error" is a defect.

`code` 0 is the member's own Stop, or an `ended` session: the `text` field says which, and `stage` `start` with `frames` 0 means no audio was ever captured. Codes 10 to 14 are the stop reasons shown to the member as `[R-10]` to `[R-14]`. These codes are part of the file format and are never renumbered.

### `session_end`
Terminal record for a normal end. Fields: `frames`, `duration_ms`, `outcome`, `skipped_records`.

### `truncated`
Terminal record written by the recovery step when a session did not end cleanly. Field: `reason`.

## Which clock the corrector follows

The render sink is a WinMM output stream on the virtual cable, so the device's own playback position is
readable. At session start the app reads it once and logs the answer, then decides:

- **mode A**: `waveOutGetPosition` with `TIME_SAMPLES` advances, so the device's position is compared with
  the frames the device actually accepted, over a ten-second window measured on the audio clock (one sample
  in 480 000 is about 2 ppm). A window containing a skipped packet is thrown away, because a skip is audio
  the device never got and would read as a whole block of drift. Two windows must agree within 50 ppm
  before the estimate is used, so the moment the stream was still paused cannot be read as a rate. A
  position that does not move while audio is produced is a fault, not drift, and the app falls back to
  mode B.
- **mode B**: the position is unavailable or unusable, so the rate comes from a least-squares fit on the
  queue depth. It collects from the first beat in both modes, so a fallback is never a cold start; the fit
  gives a usable seed after fifteen seconds (about 170 ppm, applied only beyond a 300 ppm dead-band) and
  full accuracy after two minutes (about 8 ppm, 150 ppm dead-band). The counter moves in whole 10 ms
  blocks, so a change smaller than a block is counter noise, not a rate change.

The probe reading, the chosen mode and the reason are written as `status_note` records, so a session can be
explained afterwards.

## Reading a log

- A file that ends with a terminal record (`stop`, `session_end` or `truncated`) is complete.
- A file with a torn tail is still readable; the last incomplete line is ignored.
- The analyzer reads one file and prints a short plain summary: how the session ended, how many frames and stalls, the worst frame time, resets and skips, and whether any records were dropped or skipped. Run it with the `--analyze-log` option and the path of the file.

## Changing the schema

Adding a field or a record type means: change `KINDS` in `app/src/session_log.rs`, update this file, regenerate `docs/log-schema.json` with the ignored test `regenerate_schema_document`, and bump `SCHEMA_VERSION` if old files would now be misread. Never reuse a code number.
