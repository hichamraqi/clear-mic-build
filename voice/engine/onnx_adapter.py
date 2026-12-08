#!/usr/bin/env python3
"""bench.py adapter: RVC v2 40k over the three exported ONNX graphs (E1).

Plug into the repo harness:
  python3 voice/bench/bench.py --converter module:onnx_adapter --seconds 20 --chunk-ms 160
(run from voice/engine, or set PYTHONPATH; the graphs live in --out-dir of
export_rvc_onnx.py, default /home/sandbox/onnx-out)

Contract: 16 kHz mono in, same length out. Internally: 560 ms rolling window,
ContentVec features, RMVPE F0 (mel front end in numpy, exact same recipe as
infer/rmvpe.py: 1024/160 STFT, center reflect pad, HTK mel 30-8000 Hz (librosa htk=True, as in infer/rmvpe.py),
log-clamp 1e-5), generator at 40 kHz, newest 160 ms kept, linear resample back
to 16 kHz. No retrieval index anywhere (index_rate = 0 equivalent).

Known prototype gaps, documented in ENGINE-ONNX.md: no SOLA/crossfade between
chunks (edge clicks are expected), linear resampler, per-call full-window
recompute (no conv state caching).
"""
import os
import time

import numpy as np

OUT_DIR = os.environ.get("RVC_ONNX_DIR", "/home/sandbox/onnx-out")
WINDOW = int(os.environ.get("RVC_WINDOW", "8960"))
P_LEN = WINDOW // 160
NEW = int(os.environ.get("RVC_NEW_FRAMES", "16"))
XF = int(os.environ.get("RVC_XFADE_FRAMES", "4"))   # overlap frames rendered per call
FLOW_HEAD = max(P_LEN - NEW - 24, 0)
OUT40 = (NEW + XF) * 400   # samples @40k rendered per call (new chunk + overlap)
_TAG = "" if WINDOW == 8960 else "_w%d" % (WINDOW * 1000 // 16000)
SR_IN = 16000
SR_OUT = 40000
XF16 = XF * 400 * SR_IN // SR_OUT   # overlap @16k, 640 samples = 40 ms

F0_MEL_MIN = 1127 * np.log(1 + 50.0 / 700)
F0_MEL_MAX = 1127 * np.log(1 + 1100.0 / 700)


def hann_periodic(n):
    return 0.5 - 0.5 * np.cos(2 * np.pi * np.arange(n) / n)


class Converter:
    def load(self):
        import onnxruntime as ort

        so = ort.SessionOptions()
        self.cv = ort.InferenceSession(os.path.join(OUT_DIR, os.environ.get("RVC_CV_FILE", "contentvec%s.onnx" % _TAG)), so, providers=["CPUExecutionProvider"])
        self.rmvpe = ort.InferenceSession(os.path.join(OUT_DIR, "rmvpe.onnx"), so, providers=["CPUExecutionProvider"])
        self.netg = ort.InferenceSession(os.path.join(OUT_DIR, os.environ.get("RVC_NETG_FILE", "netg%s.onnx" % _TAG)), so, providers=["CPUExecutionProvider"])
        self.mel_basis = np.load(os.path.join(OUT_DIR, "rmvpe_mel_basis.npy"))
        self.win = hann_periodic(1024).astype(np.float32)
        cents = 20 * np.arange(360) + 1997.3794084376191
        self.cents_mapping = np.pad(cents, (4, 4))
        self.ring = np.zeros(WINDOW, dtype=np.float32)
        self.rng = np.random.RandomState(7)
        self.t = {"cv": 0.0, "f0": 0.0, "netg": 0.0, "calls": 0}

    def _mel(self, audio):
        x = np.pad(audio, 512, mode="reflect")
        frames = 1 + (len(x) - 1024) // 160
        idx = np.arange(frames)[:, None] * 160 + np.arange(1024)[None, :]
        seg = x[idx] * self.win
        mag = np.abs(np.fft.rfft(seg, axis=1)).T.astype(np.float32)  # [513, T]
        mel = self.mel_basis @ mag
        return np.log(np.clip(mel, 1e-5, None)).astype(np.float32)   # [128, T]

    def _f0(self, audio):
        mel = self._mel(audio)                                       # [128, 57]
        n = mel.shape[1]
        mel = np.pad(mel, ((0, 0), (0, 32 * ((n - 1) // 32 + 1) - n)))[None]  # [1,128,64]
        hidden = self.rmvpe.run(["salience"], {"mel": mel})[0][0, :n]         # [57,360]
        center = np.argmax(hidden, axis=1) + 4
        sal = np.pad(hidden, ((0, 0), (4, 4)))
        rows = sal[np.arange(n)[:, None], center[:, None] + np.arange(-4, 5)[None, :]]
        cents_map = self.cents_mapping[center[:, None] + np.arange(-4, 5)[None, :]]
        divided = (rows * cents_map).sum(1) / rows.sum(1)
        divided[hidden.max(1) <= 0.03] = 0
        f0 = 10 * (2 ** (divided / 1200))
        f0[f0 == 10] = 0
        return f0[1:]                                                # drop pad-edge frame -> [56]

    def __init__(self):
        # Crossfade state: previous render's last XF16 samples (zeros = fade
        # in from silence on the first chunk), plus the raised-cosine ramps.
        self.tail = np.zeros(XF16, dtype=np.float32)
        t = (np.arange(XF16, dtype=np.float32) + 0.5) / XF16
        self.fade_in = 0.5 - 0.5 * np.cos(np.pi * t)
        self.fade_out = 1.0 - self.fade_in

    def convert_chunk(self, samples):
        x = np.asarray(samples, dtype=np.float32)
        self.ring = np.concatenate([self.ring[len(x):], x])

        t0 = time.perf_counter()
        feats = self.cv.run(["feats"], {"audio": self.ring[None]})[0]
        t1 = time.perf_counter()

        f0 = self._f0(self.ring)
        uv = f0 == 0
        if np.any(~uv):
            f0[uv] = np.interp(np.where(uv)[0], np.where(~uv)[0], f0[~uv])
        f0_mel = 1127 * np.log(1 + f0 / 700)
        voiced = f0_mel > 0
        f0_mel[voiced] = (f0_mel[voiced] - F0_MEL_MIN) * 254 / (F0_MEL_MAX - F0_MEL_MIN) + 1
        f0_mel = np.clip(f0_mel, 1, 255)
        pitch = np.round(f0_mel).astype(np.int64)[None]
        pitchf = f0.astype(np.float32)[None]
        t2 = time.perf_counter()

        eps = self.rng.standard_normal((1, 192, P_LEN - FLOW_HEAD)).astype(np.float32)
        audio40 = self.netg.run(["audio"], {"feats": feats, "pitch": pitch,
                                            "pitchf": pitchf, "eps": eps})[0].reshape(-1)
        t3 = time.perf_counter()

        # 40k -> 16k linear resample, newest (160 + 40 overlap) ms
        grid = np.linspace(0, OUT40 - 1, int(OUT40 * SR_IN / SR_OUT))
        cur = np.interp(grid, np.arange(OUT40), audio40).astype(np.float32)

        # Crossfade the overlap with the previous render's tail: every call
        # re-renders the first XF frames of its chunk in the new window
        # context; mixing the two renders of the same span hides the NSF
        # excitation restart that made the joins click.
        # Emission trails the render by the overlap length (40 ms): emit the
        # mixed overlap plus the body of the chunk, hold back the new tail.
        mixed = cur[:XF16] * self.fade_in + self.tail * self.fade_out
        n = NEW * 400 * SR_IN // SR_OUT
        out = np.concatenate([mixed, cur[XF16:n]])
        self.tail = cur[-XF16:]

        self.t["cv"] += t1 - t0
        self.t["f0"] += t2 - t1
        self.t["netg"] += t3 - t2
        self.t["calls"] += 1
        return out.tolist()


if __name__ == "__main__":
    # stage timing breakdown on a synthetic speech-like signal (formant sweep)
    c = Converter()
    c.load()
    sr = SR_IN
    t = np.arange(15 * sr) / sr
    f0t = 120 + 60 * np.sin(2 * np.pi * 0.5 * t)
    phase = np.cumsum(2 * np.pi * f0t / sr)
    sig = (0.3 * np.sin(phase) + 0.15 * np.sin(2 * phase) + 0.05 * np.sin(3 * phase)
           + 0.02 * np.random.RandomState(1).randn(len(t))).astype(np.float32)
    n = int(sr * 0.160)
    times = []
    for i in range(0, len(sig) - n + 1, n):
        t0 = time.perf_counter()
        out = c.convert_chunk(sig[i:i + n])
        times.append(time.perf_counter() - t0)
        assert len(out) == n
    times = np.array(times) * 1000
    calls = c.t["calls"]
    print("chunks: %d of %d ms" % (calls, n * 1000 // sr))
    print("total per chunk ms: mean %.1f  p50 %.1f  p95 %.1f  max %.1f"
          % (times.mean(), np.percentile(times, 50), np.percentile(times, 95), times.max()))
    print("stages mean ms: contentvec %.1f  rmvpe+mel %.1f  net_g %.1f"
          % (c.t["cv"] / calls * 1000, c.t["f0"] / calls * 1000, c.t["netg"] / calls * 1000))
    print("first call (cold) ms: %.1f" % (times[0]))
    import math
    rms = math.sqrt(sum(v * v for v in out) / len(out))
    bad = sum(1 for v in out if not math.isfinite(v))
    peak = max(abs(v) for v in out)
    print("last chunk out: rms %.4f  peak %.4f  non-finite %d" % (rms, peak, bad))
    print("RTF (mean, warm): %.3f" % (times[1:].mean() / 160.0))
    import resource
    print("peak RSS MiB: %.0f" % (resource.getrusage(resource.RUSAGE_SELF).ru_maxrss / 1024))