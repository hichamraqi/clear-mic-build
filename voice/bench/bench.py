#!/usr/bin/env python3
"""CPU benchmark harness for voice conversion candidates (v35 E0).

Measures, for a chunked streaming converter: real-time factor (RTF), first-packet latency,
per-chunk worst case, and peak memory. Runs offline: no network, no audio written to disk
unless --out-dir is given. Standard library only; a converter plugs in through convert_chunk().

Usage:
  python3 bench.py --converter null --seconds 20 --chunk-ms 40
  python3 bench.py --converter module:my_adapter --wav clip.wav --chunk-ms 40

An adapter module must define `class Converter` with `load(self)` and
`convert_chunk(self, samples: list[float]) -> list[float]` (same length in, same rate out).
"""
import argparse, importlib, json, math, resource, struct, sys, time, wave

RATE = 16000


class NullConverter:
    """Copies audio. Gives the harness's own overhead floor."""
    def load(self):
        pass

    def convert_chunk(self, samples):
        return list(samples)


def read_wav(path):
    with wave.open(path, "rb") as w:
        if w.getsampwidth() != 2:
            raise SystemExit("wav must be 16-bit PCM")
        ch, rate = w.getnchannels(), w.getframerate()
        raw = w.readframes(w.getnframes())
    vals = struct.unpack("<%dh" % (len(raw) // 2), raw)
    mono = [vals[i] / 32768.0 for i in range(0, len(vals), ch)]
    return mono, rate


def synth(seconds, rate=RATE):
    return [0.2 * math.sin(2 * math.pi * 220 * i / rate) for i in range(int(seconds * rate))]


def percentile(sorted_vals, p):
    if not sorted_vals:
        return 0.0
    k = min(len(sorted_vals) - 1, int(round(p / 100 * (len(sorted_vals) - 1))))
    return sorted_vals[k]


def run(conv, samples, rate, chunk_ms):
    n = max(1, int(rate * chunk_ms / 1000))
    conv.load()
    times, out_len = [], 0
    for i in range(0, len(samples) - n + 1, n):
        t = time.perf_counter()
        out = conv.convert_chunk(samples[i:i + n])
        times.append(time.perf_counter() - t)
        if len(out) != n:
            raise SystemExit("converter returned %d samples for %d" % (len(out), n))
        out_len += len(out)
    audio_s = out_len / rate
    total = sum(times)
    s = sorted(times)
    return {
        "chunk_ms": chunk_ms,
        "chunks": len(times),
        "audio_seconds": round(audio_s, 3),
        "rtf": round(total / audio_s, 4) if audio_s else None,
        "first_chunk_ms": round(times[0] * 1000, 3) if times else None,
        "p50_chunk_ms": round(percentile(s, 50) * 1000, 3),
        "p99_chunk_ms": round(percentile(s, 99) * 1000, 3),
        "worst_chunk_ms": round(s[-1] * 1000, 3) if s else None,
        "chunks_over_budget": sum(1 for x in times if x * 1000 > chunk_ms),
        "peak_rss_mb": round(resource.getrusage(resource.RUSAGE_SELF).ru_maxrss / 1024, 1),
    }


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--converter", default="null")
    ap.add_argument("--wav")
    ap.add_argument("--seconds", type=float, default=10)
    ap.add_argument("--chunk-ms", type=int, default=40)
    a = ap.parse_args()
    if a.converter == "null":
        conv = NullConverter()
    elif a.converter.startswith("module:"):
        conv = importlib.import_module(a.converter[7:]).Converter()
    else:
        raise SystemExit("unknown converter")
    samples, rate = read_wav(a.wav) if a.wav else (synth(a.seconds), RATE)
    res = run(conv, samples, rate, a.chunk_ms)
    res["converter"] = a.converter
    res["input"] = a.wav or "synthetic sine"
    res["note"] = "pass bar is RTF < 0.7 on the owner's CPU; speed only, quality needs the listening test"
    json.dump(res, sys.stdout, indent=2)
    print()


if __name__ == "__main__":
    main()
