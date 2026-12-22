## What changed

## How it was checked
- [ ] cargo test --lib and cargo test --test voice_parity pass
- [ ] cargo clippy --no-deps --all-targets -- -D warnings is clean
- [ ] Voice-path fingerprint test still matches (music off)
- [ ] Anything touching Windows audio or UI is marked "not yet tested on Windows" below

## Not tested on Windows yet
