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
- Error files are never deleted automatically.
- Global cap: 100 MB for all session files together. When it is reached, the oldest non-error files are deleted first.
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

### `heartbeat`
Written about once a second while the session runs. Fields: `frames`, `cap_now`, `cap_max`, `render_bytes`, `render_pkts`, `ppm`, `cpu_audio_us`, `pf_delta`, `handles`, `threads`, `ws_bytes`, `skips`, `resets`, `fg`.

### `frame`
One processed 10 ms frame. Fields: `frame`, `total_us`, `model_us`, `clock_us`, `render_us`, `requeue_us`, `other_us`, `cap_before`, `cap_after`, `rq_bytes`, `thread_dt_us`, `pf_delta`.
Normal sessions do not write every frame. Frames are kept in memory (the flight recorder, the last 60 seconds at 100 frames per second) and written only when an error or a stall dump is made.

### `stall`
A frame that took much longer than its budget. Fields: `frame`, `wall_us`, `total_us`, `model_us`, `clock_us`, `render_us`, `requeue_us`, `cap_before`, `cap_after`, `rq_pkts`, `thread_dt_us`, `pf_delta`, `timer_100ns`, `fg`.

### `event`
Something that happened. Fields: `code`, `value`, `text`. `code` is one of the event codes below; `value` is a small signed number for that event; `text` is a short label.

Event codes (part of the file format; never renumbered):
1 `foreground_change`, 2 `device_change`, 3 `power`, 4 `session_lock`, 5 `display_change`, 6 `tray`, 7 `user_action`, 8 `safe_reset`, 9 `skip_run`, 10 `music`, 11 `device_removed`, 12 `restart`.

### `rate_change`
Written when the session switches to coarse recording, or when the rate changes. Fields: `per_s` (records per second allowed now), `reason`.

### `voice`
Voice-changer instrumentation, written about once a second while the changer is on. Levels are per-second aggregates (RMS and peak x1e6), never audio samples. Fields: `frames`, `gate_permille` (gate gain x1000), `gate_open`, `gate_floor_e6` (tracked noise floor), `gate_rms_e6` (last input-frame RMS the gate saw), `raw_rms_e6`, `raw_peak_e6` (microphone input), `den_rms_e6`, `den_peak_e6` (voice-path input, post-denoise when denoise is on), `cin_rms_e6`, `cin_peak_e6` (converter input), `cout_rms_e6`, `cout_peak_e6` (converter output before the gate), `out_rms_e6`, `out_peak_e6` (final render frame after the voice path), `chunks`, `late`, `starves`, `alive`, `warming`, `in_drop`, `out_drop`, `vq_samples` (converted-audio queue), `inq_samples`, `outq_samples` (worker ring depths).

### `status_note`
The voice status note text, written when it changes, so the log carries what the screen line says even when a screen reader cannot catch it in time. Field: `text`.

### `log_dropped`
Written after records were dropped because the writer could not keep up. Field: `count` (how many were dropped since the last note). The audio side never waits for the disk, so this is how a gap shows.

### `stop`
Terminal record for a stop. Fields: `code`, `text`, `stage`, `first_error`, `teardown_error`, `frames`, `resets`, `skips`, `restart`.
`code` 0 is the member's own Stop. Codes 10, 11 and 12 are the stop reasons shown to the member as `[R-10]`, `[R-11]`, `[R-12]`. These codes are part of the file format and are never renumbered.

### `session_end`
Terminal record for a normal end. Fields: `frames`, `duration_ms`, `outcome`, `skipped_records`.

### `truncated`
Terminal record written by the recovery step when a session did not end cleanly. Field: `reason`.

## Reading a log

- A file that ends with a terminal record (`stop`, `session_end` or `truncated`) is complete.
- A file with a torn tail is still readable; the last incomplete line is ignored.
- The analyzer reads one file and prints a short plain summary: how the session ended, how many frames and stalls, the worst frame time, resets and skips, and whether any records were dropped or skipped. Run it with the `--analyze-log` option and the path of the file.

## Changing the schema

Adding a field or a record type means: change `KINDS` in `app/src/session_log.rs`, update this file, regenerate `docs/log-schema.json` with the ignored test `regenerate_schema_document`, and bump `SCHEMA_VERSION` if old files would now be misread. Never reuse a code number.
