# Settings UI: one Settings button, five pages, a two-control main window

Status: **specified, not implemented.** Windows-only code that the sandbox cannot type-check; it is
verified by the `windows-light` workflow on a real runner, so it lands in one reviewed step.

## What the owner asked for (2026-12-21, superseding the earlier three-tab plan)

* The main window holds **Start, Stop, the status box and one Settings button**. No combo box, no check
  box, nothing else on it. Start and Stop are the only controls that start or end audio.
* Every setting lives behind Settings, on **five pages modelled on `shift_page`**: same child window,
  same `PAGE_ORDER` tab walk, same `repair_focus`, same `announce::speak` on every change, Esc closes.
* The three tabs that exist today are removed entirely. There is no tab strip: the Settings button opens
  a small menu of the five pages, and each page has Back to that menu.

## The five pages

| Page | Controls | Settings keys |
| --- | --- | --- |
| **Microphone and route** | microphone list, route list, Refresh devices, extra gain (Increase / Lower / Zero), the resolved-name note | `input_name`, `route` |
| **Filter and model** | noise reduction on/off, model choice (DFN3 / DPDFNet), attenuation limit, bypass, "what the model is doing" line | `noise_reduction`, `denoise_model`, `quality_attn` |
| **Hum** | hum filter on/off, the live tracker readout (locked frequency, cut in dB) | `quality_hum_filter`, `quality_dehum` |
| **Music** | music on, music cable, headphone monitor device, call level, headphone level, ducking | `music_*`, `monitor_*` |
| **Level and gain** | self-monitor on/device/volume, pitch page button, audio quality page button, the level-target switch | `monitor_*`, `shift_*`, `quality_*` |

Audio quality keeps its own page (`quality_page`), opened from Level and gain; the pitch page
(`shift_page`) is opened from the same page, so no page grows past one screen of controls.

## The shape that makes it safe

Today `settings_from_ui(hwnd)` reads the main window's controls and `start()` reads them again. That is
why the controls cannot simply be deleted.

1. **Settings become the source of truth.** A page writes `clear_mic::settings::Settings` and saves it.
   Nothing else reads a control for a value that matters.
2. **`start()` takes its configuration from `settings_load()`**, resolving saved device *names* to live
   devices with `settings::same_device` / `find_same_device`, the same matching `restore_last` already
   does. A missing saved device keeps today's behaviour: the status line names it and auto-start waits.
3. **The main window keeps** `START`, `STOP`, `SETTINGS`, `STATUS`, and the tray icon.
   `MAIN_TAB_ORDER` becomes exactly those, in that order.
4. **`settings_from_ui` is deleted, not duplicated.** Its per-control reads move into the pages' own
   `command` handlers. `set_running` applies to page controls by ID; the main window only enables and
   disables `START` and `STOP`.

## Rules the implementation must keep

* No control is ever created in two windows: a control that moves, moves.
* Every change saves and is spoken, English then Arabic, like `shift_page` does today.
* Enter and Space work on every button; Tab wraps both ways through `navigation::next_id`; focus is
  repaired after any control is disabled, so it never sits on a disabled or hidden control.
* The existing tab-order tests are updated to the new orders rather than deleted.
* A session in progress does not close the pages; it disables the controls that cannot change mid-call
  and says so in the page's status line, exactly as `shift_page` does.

## Verification

1. `cargo check --bins --tests --examples` on Linux: catches everything except the Windows-only module.
2. Push to `build/merge-dpdfnet`, re-sync the public mirror, and let `windows-light` compile and run the
   suite on a real Windows runner: that is the only place `cfg(windows)` code is compiled.
3. Manual check on the runner's log: the exe builds, the tab-order tests pass, and the first status line
   still names the version and the commit.
