
## Open item for A: the Deep hum preset locks on the second harmonic

Measured on 2026-12-21 in `quality::tests::the_default_chain_cuts_the_hum_band_by_twenty_db_and_keeps_the_speech_band`
(5 s of 50 Hz hum with its first five harmonics, then 2 s of the same hum with speech over it):

- `HumPreset::Balanced`: A locks near the 50 Hz fundamental and the hum band drops by about 20 dB.
- `HumPreset::Deep`: A locks at **101.6 Hz** (the second harmonic). The cut lands on 100 Hz and leaves the 50 Hz
  fundamental untouched, so the hum a member hears is unchanged.

Deep is therefore not the shipped default: `Quality::DEFAULT.hum_preset` is `Balanced`. Deep returns to the
default only when that test locks it near the fundamental. The test is the acceptance check, not a formality.
