# Stall experiments: protocol and what to compare

Status: protocol only. No measurements have been taken yet. Audio devices and a real Windows machine are needed,
and none were available for the v34 coding work. Results will be written into REPORT.md, not here.

## Goal

Decide whether the v34 stall rules (safe capture reset, render skip runs, debt-based lateness) keep a call
clean under the disturbances listed below, and whether a session stops only where the rules say it should.

## Arms

- Arm A: the build tagged or committed just before the render skip enforcement commit (76d7adb).
  It stops on 50 consecutive skipped packets with no reason code.
- Arm B: the tip of the branch under test. It stops on 100 consecutive skipped packets with reason R-12.

Both arms use the same exe type, the same microphone, the same virtual cable pair, the same Windows power plan
and the same Start/Stop routine. Run each scenario at least three times per arm, alternating arms, with a
reboot between sets if the machine has been on for more than four hours.

## Disturbances (scenario names match the fake-based tests in the policy module)

| Scenario | How to produce it | Expected under the rules |
| --- | --- | --- |
| stall_25ms_every_500ms | Background load that pauses processing 25 ms every 500 ms | Frames recover, no safe reset, no stop |
| stall_30ms_requeue_x6 | Six 30 ms stalls in a row | Requeued capture, no stop |
| freeze_120ms | One 120 ms freeze (suspend the worker or a heavy foreground job) | One safe reset, session continues |
| freeze_800ms | One 800 ms freeze | Capture backlog stop, R-10, no raw audio sent |
| render_jam_300ms | Block the output device for about 300 ms | Skip run logged, no stop |
| render_jam_1200ms | Block the output device for about 1.2 s | Skip run reaches 100, stop with R-12 |
| device_removed | Unplug or disable the virtual cable during a session | Stop with a clear message, no crash |
| reset_storm_4_in_30s | Keep the capture backlog refilling (repeated freezes) | Stop with R-11 at the fourth reset |
| timer_resolution_15ms | Run with the system timer at its coarse default | No stop from the timer alone |

## What to read from the log

Use the session log and the analyzer (`clear-mic --analyze-log <file>`). Fields and events to compare:

- Event 8 or 33 (safe reset) count, and frames discarded per reset.
- Event 34 (skipped render packets, cumulative) and event 35 (skip run: start time in ms, length, queue bytes at
  the start and at the last skip). Compare the longest run and the total.
- Heartbeat fields `skips`, `resets`, `render_bytes`, `render_pkts`.
- Stall records: count and the largest `total_us`.
- The stop line: its reason code (10, 11 or 12) and its text.
- Arm A has no code; a stop there is recorded as a plain error, so mark it by hand.

## Pass rules

1. A scenario marked "no stop" must end with the session still running at the planned end.
2. Each stop must carry the expected code, and the stop must come at the expected count (100 skips, the fourth reset).
3. No raw microphone audio may reach the call in any scenario. Check the output side by ear or with a loopback recording.
4. Skip runs shorter than 100 packets must be logged as runs, not as stops.

## Not covered here

- Real device behaviour under a real call app.
- Long sessions (more than one hour); see the manual section in REPORT.md.
- Any change to the voice processing itself. The protocol only compares the stability rules.

## A0 switches (v34)
Two scheduling changes are on by default and can be turned off one at a time for an A/B run:

| Flag | What it turns off |
| --- | --- |
| `--no-timer-resolution` | the 1 ms Windows timer request (`timeBeginPeriod(1)`) |
| `--no-event-capture` | event-driven capture: the audio loop wakes when Windows finishes a capture buffer (wait up to 5 ms) instead of sleeping 1 ms and polling |
| `--mmcss-pro-audio` (opt-in, off by default) | switches the audio thread's MMCSS task from "Audio" to "Pro Audio" to test whether it reduces stalls |
| `--no-power-throttle-optout` | the opt-out from Windows power throttling (execution speed and timer-resolution throttling) |

Run the same disturbance (open Chrome or Telegram, run a disk-heavy task) three times with the default and three times
with one flag, alternating, and compare the stall counts and the longest stall in the session logs
(`clear-mic --analyze-log-ar <file>`). Not yet tested on real Windows. 
