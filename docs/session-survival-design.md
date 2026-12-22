# Session survival: the stall, the debt policy, and the recovery design

Status: design for review. Nothing here is implemented yet; the code that exists is named per item.

## What the numbers say

From the stopped session (74 minutes, 444,641 frames):

| stage | mean | max |
| --- | --- | --- |
| total | 2,480 us | 2,665,246 us |
| model | 2,074 us | 725,981 us |
| clock | 94 us | 878 us |
| render | 310 us | 1,939,186 us |
| capture requeue | 110 us | 68,114 us |

The four stage maxima sum to 2,734,159 us, which is **68,913 us more than the total maximum**, so the
maxima did not all happen in one frame: model and render did. The 79 us between model+render and the
total only shows the clock stage took 79 us in that frame; it does not prove the two stalls were one
continuous freeze. What it does prove is the important part: **render alone cannot account for 2.665 s**,
because its own maximum is 1.939 s.

Consequence for the diagnosis: the worker was starved or blocked twice inside one frame, in two
different stages, with a normal clock stage between them. That shape points outside the app (scheduler
starvation, DPC/ISR storm, page faults under memory pressure, endpoint/audiodg reinitialisation) rather
than at one slow call. It does not excuse the app: the app had no way to survive it.

## Why the session died

`Debt::frame` adds `elapsed - 10 ms` to a running debt and returns `Err` in the same frame once the debt
passes 1,000 ms. One 2,665 ms frame therefore added 2,655 ms and ended the session in that same frame.
There is no trim inside the frame that could have returned the time: the trim lives in `clock.push`,
which runs after the model stage. So the direct cause of death is the debt policy, and its own premise
(a frame this late means the machine cannot run a session) is wrong for a one-off external stall.

## The design

### 1. The debt becomes a health signal, and two states replace one budget

A late frame drops stale audio and returns to the live edge. Two states, two responses:

- **broken**: silence, or gaps that make speech unintelligible. The member hears an announcement
  (`announce::speak` exists) and the session stops after 60-90 seconds if it has not recovered.
- **degraded but working**: raw passthrough, or light dropping. The session never stops for this.

Both states are recognised by numbers, not by opinion: silence packets per minute, drop rate, and the
longest gap. A single "30 minutes of degradation" budget is wrong in both directions: it would keep a
dead call alive and it would end a working one.

### 2. One independent supervisor, outside the audio worker

A thin thread reads an atomic heartbeat published by the audio worker every frame. If the heartbeat has
not advanced for 500 ms it records a stall (stage, wall time, thread CPU, queue depths before and after,
measured ppm, bypass state) and performs the recovery decision itself. It never locks a `HWAVEOUT` and
never touches a queue another thread owns; it sets state the audio worker reads when it returns, and it
can switch the raw path on its own.

### 3. Separate owners for capture, DSP and render

Three gaps the split must close, named here so they are not forgotten in the code:

- the audio thread still takes the status mutex once a second, and the UI takes the same one. After the
  split the audio thread must never take it: the status is published through the preallocated double
  buffer and an atomic pointer.
- a render thread that never returns from `waveOutWrite` has no ceiling. It gets one: after N seconds
  the supervisor stops and reopens the endpoint, and the old thread is abandoned, not joined.
- the DSP generation has a named cap, so a stuck generation can be retired.

Today one worker waits for capture, copies and requeues the block, runs the model, the clock, the music
mix and the render send, in that order. A render stall therefore also stops capture requeueing, which is
why the same window produced six capture safe resets. The split:

- capture thread: owns the 32-buffer waveIn ring, requeues immediately, publishes (sequence, frame)
- DSP thread: owns the model, the clock and the music mix; publishes (sequence, packet)
- render thread: owns the cable send, always takes the **newest** packet and drops stale ones

Every ring is fixed size, allocated at session start, and sequence-numbered, so a consumer can tell
stale from live. The voice-changer keeps its own worker (it already has one).

A split does not make a blocked endpoint pass audio. It guarantees that DSP failure does not silence the
mic and that capture and render survive independently.

### 4. Raw path: a policy value, not a redesign

The render thread's reaction to a stale DSP frame is a policy value (`Stop` or `Raw`), so the bypass can
be switched on by a decision the owner makes without touching the design.



`BypassMix` already exists and is wired: 576 samples (12 ms) equal-power crossfade, raw delayed by
`delay_samples`, mixed before `clock.push` so the servo, limiter and gain stay in the path, with tests.
What is missing is the trigger, a last-known-good `delay_samples` (it returns 0 when the chain is off),
and the status line. No second producer is ever added to the render ring.

### 5. Thresholds computed per session, and a real age measurement

- `delay_samples()` at prepare time is `prebuffer (100-1500 ms) + latency_hint + resamplers`, so the
  ceiling is not 500 ms: the prebuffer alone can be 1500. The raw delay ring at 32 frames (320 ms) is
  five times too short at the top of that range. The ring is sized from the value measured at prepare,
  with a floor so it can never be zero.
- `stale = max(400 ms, 2 x chunk + 100 ms)`.
- the primary input to the recovery decision is the **measured age** of a frame against the newest
  sequence number, taken from the rings (which carry `(seq, qpc)`), not the computed threshold; the
  computed value is the fallback when no measurement is available.

### 6. Which thread owns the clock

The sensor is the driver's queue depth, which only the render side can see; the actuator is the resample
ratio, which is applied inside the DSP chain. The controller therefore stays **with the actuator** in the
DSP thread, and the sensor crosses over as a sequence-numbered atomic published by the render thread:
`(depth_samples, produced_seq, qpc)`.

That choice has a cost, and it is checked rather than assumed: the loop's feedback is one frame old
(10 ms) and its sensor is quantised to 10 ms blocks. The servo's time constants are tens of seconds, so
a 10 ms feedback delay should be irrelevant, but the loop's stability is verified in simulation with that
delay and that quantisation before the split lands.

### 6a. What the clock equivalence guard covers, and what it does not

`gain_zero_clock_output_identical_to_approved_v21` asserts one thing, and only this: **bit-exact against
the v2.1 clock for the whole session while no device rate has been measured (`feed_target == 0`)**. That
scope is the reason the servo keeps two paths. With a measured rate the anti-windup, the wider correction
limit and the trim band are justified by the measurement; without one they would steer a correction
nothing measured, so the unmeasured path is the v2.1 servo verbatim, clamps included.

The guard runs 36 s of audio, not five. When the new dynamics ran unguarded the first differing sample
was at 1.993 s (frame 200 sample 142, 2 ULP) and the difference peaked between 14 s and 18 s; a short run
would pass on the identical prefix and prove nothing.

The cause of that divergence was **the correction value**, not the resampler. Two seconds of bit-identical
prefix settle that: resampler, model, limiter and gain were all producing the same bits, and what differed
was the ratio the servo asked for. "A sub-sample phase difference" describes how the difference appears at
the output; it is not the explanation.

Checked when the gate landed, all bit-exact, 60 s each: unmeasured against v2.1 (zero differing samples),
and the measured path (feed_forward -300 ppm) against the pre-gate build (zero differing samples), so the
drift fix keeps its behaviour where a measurement exists.

### 7. Measurements before any further soak

- `pf_delta` is written as a constant zero today; it must be the real page-fault delta per heartbeat.
- `cap_before` belongs in the stall record.
- `last_8_late_thread_cpu` and `last_8_late_intervals` must be surfaced where a stall can be read.
- `ws_bytes` already comes from `resmon`; a working set that collapses before a stall is the cheapest
  proof of memory pressure.
- the drift line must separate four numbers: measured device ppm, applied correction ppm, saturation,
  and dropped samples.
- `performance-latest.json` is written only at stop, so an export taken during a session carries zeros
  and no build identity. It must be updated periodically with the live numbers and the same build stamp
  the log uses, because it is the file a member is asked to send.

### 8. Tests

Fault injection for a blocked stage, a stall that must not end the session, bypass engagement with a
12 ms crossfade, a counting allocator asserting zero allocations on the audio path, and the restart cap.

## Order of work

1. the measurements in section 7, including `performance-latest.json` (cheapest, and they make the
   next soak decisive)
2. the supervisor in section 2
3. the two states and the debt policy in section 1
4. the split in section 3, with section 5's thresholds and the clock decision in section 6
5. the `Raw` policy value in section 4, once the owner decides automatic or manual
