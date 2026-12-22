# Voice-character pitch work: paused state

the author asked for Clear Mic work to be paused. Nothing here is running and nothing is scheduled. This file is the
pick-up point: read it with `DECISIONS.md` (D-20 to D-37 are the pitch record) and the gates in
`app/tests/casting_gates.rs`.

Last commit `965de4f`, mirror snapshot `21baf35b`, branch `release/3.0.0.5`, clippy clean, full suite green.
Nothing was built for his machine during this work and none of it is in the build he is testing.

## Where it stopped

Stage one of the voice-character engine is the F0 path alone: a per-partial harmonic resynthesis whose pitch follows
his track, behind its own switch and its own tests, with the shipping path unchanged.

Settled and in the code:

- Octave decision per frame from 1/k weighted harmonic energy, halving only, 1.15 margin for the initial decision.
- Octave hysteresis on the decision only, never on the pitch value: a running index anchored for 120 ms, and a
  candidate exactly an octave away must beat the anchor by 2.5 (D-32; the margin was chosen for character stability,
  not for parity).
- 70 Hz floor as a written-down floor, with a bounded 200 ms hold and a settle at the floor, now a pure function
  `floor_hold` with unit tests (D-37). Below it, no guessing.
- One definition of voiced, shared by the gate and the engine.
- The gate's reference is full-rate YIN per hop applying the engine's own spectral octave rule, with the old
  decimated reference printed beside it.
- Normalisation on the two-second median of `f0_m`, powered to match the render (D-33, D-34).

Numbers on the three Arabic clips (release build, `/tmp/ar/clip1..3.wav`):

| clip | T1c character | parity | median out | envelope SD | level |
| --- | --- | --- | --- | --- | --- |
| 1 | 1 run, 100% | 90.1% | 202.6 Hz | 1.51 dB | -0.41 dB |
| 2 | 1 run, 100% | 84.7% | 205.3 Hz | 1.88 dB | -0.64 dB |
| 3 | 1 run, 100% | 64.2% | 208.5 Hz | 1.90 dB | -0.26 dB |

T1c meets main's threshold on all three. clip3's parity is information only by main's decision: the character holds,
and the octave disagreement on his low voice is the remaining known gap.

## Open, in the order main set

1. **Envelope, the real work.** T0b wants 1 dB SD of the 20 ms block level; the clips give 1.5 to 1.9. Cause is
   localised (D-36): the trim is chasing a level that moves faster than its 10 ms smoother, and the gain moves 2 to 3
   dB between neighbouring hops. A faster trim measured worse. Main asked for two options with numbers: a smoother
   that adapts its own time constant to how fast the level is moving, or accepting the tail and saying so. Price the
   adaptive one on T6 before proposing it. Do not touch the 1 dB gate, and do not implement a realised-RMS trim.
2. **clip3's median**, 0.2 Hz above the band top. Not tuning: the engine's promised pitch is 205.0 and the 60 ms
   tracker reads 208.5 off the rendered audio, so it is a window-and-statistic effect on a fast-moving low voice
   (D-34, D-37). Do not move the band.
3. **BORE** (stage two: formants, the old man and child presets, the parameter slew) is not started and must not
   start without main saying so.

## Constraints that did not change

Never claim Windows audio validation: CI compiles and runs unit tests, and there is no Windows machine here. Every
change is committed and pushed, the mirror is kept in sync with `scripts/sync-mirror.sh` run from the repo root, no
secrets in the repo, nothing paid. The gates stay `#[ignore]`d except the three settled ones, which now run in CI
(`casting_settled_gates`). The signed updater channel is not touched without the author's explicit go.

## Reproducing the numbers

`CLEAR_MIC_CASTING_CLIP=/tmp/ar/clipN.wav cargo test --release --test casting_gates -- --ignored --nocapture`
Dumps: `CLEAR_MIC_CASTING_F0` (per-hop pitch), `CLEAR_MIC_CASTING_HOPS` (per-hop trim numbers),
`CLEAR_MIC_CASTING_BLOCKS` (block level error), `CLEAR_MIC_CASTING_DUMP` (in/out pitch pair). The clips live in
`/tmp`, which does not survive a reboot: if they are gone they have to be re-recorded, they are not in the repo.
