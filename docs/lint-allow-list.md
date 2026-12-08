# Clippy allow-list (legacy items)

CI runs `cargo clippy --no-deps --all-targets -- -D warnings` from the `app` folder.
Every allow below is a file-level or item-level attribute in the source. Each one is
legacy code that was reviewed and left alone on purpose, so that no behaviour changes.
Shrink this list when a file is changed; do not add entries for new code.

| File | Allowed lints | Why |
| --- | --- | --- |
| app/src/gain.rs | possible_missing_else, suspicious_assignment_formatting | frozen gain code (DSP), style only |
| app/src/limiter.rs | possible_missing_else, suspicious_assignment_formatting | frozen limiter (DSP), style only |
| app/src/music.rs | should_implement_trait (Ramp::next, Ducker::next) | names kept so callers do not change |
| app/src/performance.rs (one test) | field_reassign_with_default | test sets counters to extreme values on purpose |
| app/src/bin/win/clock.rs | dead_code, needless_range_loop | frozen clock servo; some items used only by tests |
| app/src/bin/win/trial.rs | possible_missing_else | frozen trial code |
| app/src/bin/win/diagnostics.rs | dead_code | legacy event variants kept for old logs |
| app/src/bin/measure.rs | chunks_exact_to_as_chunks | measurement tool |
| app/tests/reference/*.rs | dead_code, suspicious_assignment_formatting, format_in_format_args | frozen reference copies of older code |
| app/tests/nonmodel_equivalence.rs | manual_is_multiple_of | frozen test |
| app/examples/adaptive_census.rs | needless_range_loop, manual_is_multiple_of | legacy example |

Not allowed: anything in app/src/session_log.rs, app/src/policy.rs, app/src/selftest.rs, app/src/startup.rs.
Dependency warnings (upstream DeepFilterNet path crate) are outside this list: `--no-deps` leaves them out.
