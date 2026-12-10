# Voice pack format (draft v0)

A voice pack is one folder the owner copies in by hand. The app never downloads one.

```
<pack name>/
  pack.json        manifest (below)
  model/           the converter weights, in the format the chosen model needs
  target/          reference audio of the target voice (the owner's own or a voice with written consent)
  LICENSES.txt     licence text for each file in model/ and target/
  CONSENT.txt      who the target voice belongs to and that they agreed to this use
```

## pack.json

| Field | Type | Meaning |
| --- | --- | --- |
| `format` | integer | 0 for this draft. The app refuses any other value. |
| `name` | text | Name shown to the user. Plain text, used as the NVDA label. |
| `model_id` | text | Which converter this pack is for (set by MODEL-SELECTION.md once chosen). |
| `sample_rate` | integer | Rate the model expects. |
| `chunk_ms` | integer | Streaming chunk size the pack was tested at. |
| `files` | list | Each file with its `path` and `sha256`. The app checks every hash before loading. |
| `languages_tested` | list | Languages the pack author tested. Informational. |
| `licence_confirmed` | boolean | Required. `false` refuses the pack. Set true only after the licence of the voice, its training data and its base model was read at the source. A LICENSES.txt that says "to be confirmed" also refuses the pack. |

## Rules the app enforces

1. No network. Loading reads only the chosen folder.
2. Every file hash must match the manifest. A mismatch refuses the pack and says why in the status line.
3. No audio from the pack or the session is written to disk.
4. Off means off: with no pack selected the voice path is bit-identical to the plain build.
5. The pack is chosen explicitly by the user. There is no automatic pick and no switch while a session runs.
6. Missing `CONSENT.txt` or `LICENSES.txt` refuses the pack.
7. If conversion falls behind real time, the session stops with a clear message. It never falls back to the raw microphone silently.

## Open points

- The final weights format depends on the model chosen in MODEL-SELECTION.md (for MeanVC2 a community ONNX port exists).
- Whether a pack can hold several target voices.

## Converter contract (app side, v35)

- `voicepack::Converter`: `chunk_samples()` samples in at the pack sample rate, converted samples appended to `out`; optional `sample_rate()` (must equal the manifest rate, 0 = same) and `latency_hint_ms()` (status text only).
- `voicepack::ConverterFactory`: `supports(model_id)` and `build(manifest, read)`. The engine crate implements it for "rvc-v2-40k". Build only runs on a pack that already passed `verify_pack`.
- `VoiceStage::enable_from_pack(factory, manifest, read)` turns the stage on; `stats()` gives chunks, last, max and mean ms, late chunks, passthrough chunks. The caller resamples device audio to `rate()`.
- Overload: default `OverloadPolicy::Stop` (rule 7, session stops, raw mic never used). `Passthrough` sends the raw microphone for late chunks instead and is opt-in only, with the count in `stats().passthrough_chunks` so the UI can say so.
- Rate rule: the converter's `sample_rate()` is the rate the stage runs at (the engine runs 16 kHz in and out). `pack.json` `sample_rate` is metadata about the model's internal rate (40000 for RVC v2) and is only used when the converter reports 0.

## Quality / speed profiles

- Optional `pack.json` fields: `"group"` (the voice name, shared by all profiles of that voice) and `"profile"`: `"full"` (original full precision, default) or `"fast"` (faster int8). Each profile is its own verified pack folder, for example `hicham-quality` and `hicham-fast`.
- `voicepack::resolve_profile(packs, group, quality)` gives the folder for the user's choice. A missing profile is an error the UI announces. There is no silent fallback and no automatic switching.
- `Quality::label()` is the exact text for the screen reader. `build_choices` adds it to the label of grouped packs. The choice is made before Start and locked while a session runs, like the voice. `VoiceStage::quality()` reports the active profile.
