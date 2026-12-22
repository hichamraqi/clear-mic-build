# Clear Mic report

Honest status of what has and has not been checked. Updated as work lands.

## Verified (automated, on Linux and on a GitHub Windows runner)

- Unit and scenario tests for stop logic, restart decisions, safe reset, device-removed stop (code 13), timing switches, log format, log analyzer (English and Arabic), diagnostic ZIP, music mixer maths, guards and limiter.
- Clippy clean with warnings denied (host build). Windows target compiles.
- CI on GitHub: Linux tests and lint, Windows build check with the full test suite. See DECISIONS.md for the parity test rule.

## Unverified on real Windows

Nothing below has been run by a person on a real Windows machine with a real microphone and a real virtual cable.

- Event-driven capture (`--no-event-capture` turns it off) and its effect on stalls.
- Timer resolution request and power-throttling opt-out (`--no-timer-resolution`, `--no-power-throttle-optout`), whether Windows actually applies them (the session log records the request).
- Optional MMCSS "Pro Audio" class (`--mmcss-pro-audio`, off by default).
- Structured session log written by the app, retention at 100 MB, and the diagnostic ZIP with SUMMARY.md.
- Device-removed stop when the microphone stops delivering frames. Other device errors are not mapped to code 13 yet.
- Music mixer: voice plus music into the call route, optional headphone monitor, ducking, same-cable refusal, limiter, levels. Reviewed in code with 19 unit tests, never heard.
- Tray behaviour, start with Windows, keyboard order and NVDA speech for every control.
- Long sessions (hours) under real load.

## Not done yet

- Process counters in the session log (handles, threads, memory) and the foreground app name are zero or empty. Commit and exe hashes in the log are empty.
- Version rename to 3.0.0.5 (`scripts/set-version.sh`, final merge only).
- v35 voice changer (research and bench harness only, nothing in the app).
