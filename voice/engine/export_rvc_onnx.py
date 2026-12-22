#!/usr/bin/env python3
"""Export the RVC v2 40k voice pipeline to ONNX, index-free (E1, branch `engine`).

Three graphs are exported, all fixed-shape so ONNX Runtime can run them on CPU
with no Python at inference time:

  contentvec.onnx  audio [1, WINDOW] @16k  -> features [1, CV_FRAMES, 768]
                   (RVC v2 = last hidden state of the 12-layer ContentVec,
                   no final_proj, no input normalization per the RVC asset config)
  rmvpe.onnx       mel [1, 128, 64]        -> salience [1, 64, 360]
                   (E2E network only; the mel front end and the cents decode
                   stay in plain code, see onnx_adapter.py)
  netg.onnx        features, coarse pitch, continuous f0, flow noise
                   -> new audio [1, 1, NEW_FRAMES*400] @40k
                   (SynthesizerTrnMs768NSFsid.infer with skip_head/return_length
                   baked in, speaker id baked in, NSF vocoder)

The retrieval index (the 176 MB speaker.index) is NOT used anywhere: RVC runs
with index_rate = 0, which the upstream code supports natively. Nothing here
reads or writes session audio; exported graphs are written under --out-dir.

Reference implementation: RVC-Project/Retrieval-based-Voice-Conversion-WebUI,
commit 81eed5e8f68b6bed1789f682fe78cdd324495afc (infer/module/models.py,
infer/rmvpe.py, infer/hubert.py). ContentVec and RMVPE weights are the official
RVC assets (lj1995/VoiceConversionWebUI on Hugging Face); their SHA-256 are
recorded in ENGINE-ONNX.md.

Subcommands: contentvec | rmvpe | netg | parity | all
"""
import argparse
import os
import sys

import numpy as np
import torch
from torch import nn
from torch.nn import functional as F

# ---- streaming geometry (all fixed, frames at 100 Hz = hop 160 @16k) ----
# Window size is selectable via env for latency/context tradeoff experiments;
# every exported graph is tagged with its window in the filename.
SR_HUBERT = 16000
SR_OUT = 40000
WINDOW = int(os.environ.get("RVC_WINDOW", "8960"))   # 560 ms default @16k
CV_FRAMES = WINDOW // 320 - 1                        # contentvec conv frames (stride 320)
P_LEN = WINDOW // 160                                # generator frames (100 Hz)
NEW_FRAMES = int(os.environ.get("RVC_NEW_FRAMES", "16"))  # 160 ms returned per call
# Chunk-join smoothing: each call renders XF extra frames before the new
# chunk; the caller crossfades that overlap with the previous render's tail.
# Without it every call restarts the NSF excitation and the joins click
# (the author heard the stutter on 2026-12-08).
XF_FRAMES = int(os.environ.get("RVC_XFADE_FRAMES", "4"))   # 40 ms overlap
RET_FRAMES = NEW_FRAMES + XF_FRAMES
SKIP_HEAD = P_LEN - RET_FRAMES
FLOW_HEAD = max(P_LEN - NEW_FRAMES - 24, 0)  # upstream rule in models.py infer()
DEC_HEAD = SKIP_HEAD - FLOW_HEAD
OUT_SAMPLES = RET_FRAMES * (SR_OUT // 100)
MEL_FRAMES_RAW = 1 + WINDOW // 160
MEL_FRAMES_PAD = (MEL_FRAMES_RAW + 31) // 32 * 32
WIN_TAG = "_w%d" % (WINDOW * 1000 // SR_HUBERT)      # e.g. _w560

HUBERT_DIR = os.environ.get("RVC_HUBERT_DIR", os.path.expanduser("~/rvc-src/assets/hubert_base"))
RMVPE_PT = os.environ.get("RVC_RMVPE_PT", os.path.expanduser("~/rvc-src/assets/rmvpe/rmvpe.pt"))
RVC_SRC = os.environ.get("RVC_SRC", os.path.expanduser("~/rvc-src"))
sys.path.insert(0, RVC_SRC)


def export_contentvec(out_dir, opset):
    from transformers import HubertModel

    # The official RVC asset is stored fp16; upstream loads it as fp32 when
    # is_half is false (infer/hubert.py load_hubert_model), so we do the same.
    model = HubertModel.from_pretrained(HUBERT_DIR, local_files_only=True,
                                        torch_dtype=torch.float32)
    # Bake weight-norm parametrizations into plain weights (deployment form;
    # also required for ONNX quantization, which needs initializers).
    from torch.nn.utils import parametrize
    for m in model.modules():
        if parametrize.is_parametrized(m, "weight"):
            parametrize.remove_parametrizations(m, "weight", leave_parametrized=True)
    model.eval()

    class CV(nn.Module):
        def __init__(self, m):
            super().__init__()
            self.m = m

        def forward(self, audio):
            return self.m(input_values=audio, return_dict=False)[0]

    cv = CV(model)
    audio = torch.zeros(1, WINDOW)
    path = os.path.join(out_dir, "contentvec%s.onnx" % (WIN_TAG if WINDOW != 8960 else ""))
    torch.onnx.export(
        cv, (audio,), path, opset_version=opset,
        input_names=["audio"], output_names=["feats"],
    )
    print("wrote", path, os.path.getsize(path) // 2**20, "MiB")
    return path


def export_rmvpe(out_dir, opset):
    from infer.rmvpe import E2E

    model = E2E(4, 1, (2, 2))
    ckpt = torch.load(RMVPE_PT, map_location="cpu")
    model.load_state_dict(ckpt)
    model.eval().float()

    mel = torch.zeros(1, 128, MEL_FRAMES_PAD)
    path = os.path.join(out_dir, "rmvpe.onnx")
    torch.onnx.export(
        model, (mel,), path, opset_version=opset,
        input_names=["mel"], output_names=["salience"],
    )
    print("wrote", path, os.path.getsize(path) // 2**20, "MiB")
    # Mel filter bank, dumped so the Rust port and this adapter use the exact
    # same basis (librosa Slaney mel, sr=16000, n_fft=1024, 128 mels, 30-8000 Hz).
    from librosa.filters import mel as librosa_mel

    basis = librosa_mel(sr=16000, n_fft=1024, n_mels=128, fmin=30.0, fmax=8000.0, htk=True)
    np.save(os.path.join(out_dir, "rmvpe_mel_basis.npy"), basis.astype(np.float32))
    print("wrote rmvpe_mel_basis.npy", basis.shape)
    return path


def load_net_g(pth_path):
    from infer.module.models import SynthesizerTrnMs768NSFsid, SynthesizerTrnMs768NSFsid_nono

    cpt = torch.load(pth_path, map_location="cpu")
    cpt["config"][-3] = cpt["weight"]["emb_g.weight"].shape[0]
    if cpt.get("f0", 1) != 1 or cpt.get("version", "v1") != "v2":
        raise SystemExit("this exporter covers f0=1 v2 checkpoints only")
    net_g = SynthesizerTrnMs768NSFsid(*cpt["config"], is_half=False)
    del net_g.enc_q
    net_g.load_state_dict(cpt["weight"], strict=False)
    net_g = net_g.float().eval()
    net_g.remove_weight_norm()
    return net_g


class NetGOnnx(nn.Module):
    """Fixed-shape slice of SynthesizerTrnMs768NSFsid.infer: full context in,
    newest RET_FRAMES (new chunk + XF overlap frames) of audio out. Speaker id
    and noise scale are baked in; the flow sampling noise arrives as an input
    so callers control it."""

    def __init__(self, net_g):
        super().__init__()
        self.enc_p = net_g.enc_p
        self.flow = net_g.flow
        self.dec = net_g.dec
        self.register_buffer("g", net_g.emb_g.weight[0].detach().view(1, -1, 1).clone())

    def forward(self, feats, pitch, pitchf, eps):
        # feats [1, CV_FRAMES, 768] -> repeat last frame, nearest x2 upsample to 100 Hz
        f = torch.cat([feats, feats[:, -1:, :]], 1)
        f = F.interpolate(f.permute(0, 2, 1), scale_factor=2).permute(0, 2, 1)
        f = f[:, :P_LEN, :]
        lengths = torch.full((1,), P_LEN, dtype=torch.long)
        m_p, logs_p, x_mask = self.enc_p(f, pitch, lengths, FLOW_HEAD)
        z_p = (m_p + torch.exp(logs_p) * eps * 0.66666) * x_mask
        z = self.flow(z_p, x_mask, g=self.g, reverse=True)
        z = z[:, :, DEC_HEAD:DEC_HEAD + RET_FRAMES]
        x_mask = x_mask[:, :, DEC_HEAD:DEC_HEAD + RET_FRAMES]
        nsff0 = pitchf[:, SKIP_HEAD:SKIP_HEAD + RET_FRAMES]
        return self.dec(z * x_mask, nsff0, g=self.g, n_res=RET_FRAMES)


def _patch_randn_fixed(seed=1234):
    """Make every torch.randn_like deterministic; used for the parity export and
    its torch reference so both see identical noise (baked as constants)."""
    rng = torch.Generator().manual_seed(seed)
    cache = {}

    def fake(t, **kw):
        key = tuple(int(s) for s in t.shape)  # shapes are static here; traced
        # tensors would not match a plain tuple(t.shape) from the warm-up run
        if key not in cache:
            cache[key] = torch.randn(t.shape, generator=rng)
        return cache[key]

    torch.randn_like = fake
    return cache


def export_netg(pth_path, out_dir, opset, parity=False):
    net_g = load_net_g(pth_path)
    wrapper = NetGOnnx(net_g)
    feats = torch.zeros(1, CV_FRAMES, 768)
    pitch = torch.ones(1, P_LEN, dtype=torch.long)
    pitchf = torch.ones(1, P_LEN) * 150.0
    eps = torch.zeros(1, 192, P_LEN - FLOW_HEAD)
    tag = WIN_TAG if WINDOW != 8960 else ""
    name = "netg%s_parity.onnx" % tag if parity else "netg%s.onnx" % tag
    path = os.path.join(out_dir, name)
    orig = torch.randn_like
    if parity:
        # Legacy tracer so the deterministic randn_like patch is honored and
        # the fixed noise is baked into the graph as constants (the dynamo
        # exporter traces aten.randn.generator instead and fails). Pre-warm the
        # noise cache with a real run so tracing only sees plain tensors, never
        # the generator.
        _patch_randn_fixed()
        with torch.no_grad():
            wrapper(feats, pitch, pitchf, torch.randn_like(eps))
    try:
        torch.onnx.export(
            wrapper, (feats, pitch, pitchf, eps), path, opset_version=opset,
            input_names=["feats", "pitch", "pitchf", "eps"], output_names=["audio"],
            dynamo=False,
        )
    finally:
        torch.randn_like = orig
    print("wrote", path, os.path.getsize(path) // 2**20, "MiB")
    return path


def parity(pth_path, out_dir):
    """Numeric check: exported graphs vs their torch parents on real-ish inputs."""
    import onnxruntime as ort

    print("== contentvec ==")
    from transformers import HubertModel

    model = HubertModel.from_pretrained(HUBERT_DIR, local_files_only=True,
                                        torch_dtype=torch.float32).eval()
    rng = np.random.RandomState(0)
    audio_np = rng.randn(1, WINDOW).astype(np.float32) * 0.05
    with torch.no_grad():
        ref = model(input_values=torch.from_numpy(audio_np), return_dict=False)[0].numpy()
    sess = ort.InferenceSession(os.path.join(out_dir, "contentvec.onnx"))
    got = sess.run(["feats"], {"audio": audio_np})[0]
    print("max abs diff", float(np.abs(ref - got).max()))
    del model, sess, ref, got
    import gc; gc.collect()

    print("== rmvpe ==")
    from infer.rmvpe import E2E

    m = E2E(4, 1, (2, 2))
    m.load_state_dict(torch.load(RMVPE_PT, map_location="cpu"))
    m.eval().float()
    mel_np = rng.randn(1, 128, MEL_FRAMES_PAD).astype(np.float32)
    with torch.no_grad():
        ref = m(torch.from_numpy(mel_np)).numpy()
    sess = ort.InferenceSession(os.path.join(out_dir, "rmvpe.onnx"))
    got = sess.run(["salience"], {"mel": mel_np})[0]
    print("max abs diff", float(np.abs(ref - got).max()))
    del m, sess, ref, got
    import gc; gc.collect()

    print("== net_g (deterministic parity graph, baked noise) ==")
    net_g = load_net_g(pth_path)
    wrapper = NetGOnnx(net_g)
    orig = torch.randn_like
    _patch_randn_fixed()
    feats_np = rng.randn(1, CV_FRAMES, 768).astype(np.float32)
    pitch_np = np.full((1, P_LEN), 60, dtype=np.int64)
    pitchf_np = np.full((1, P_LEN), 220.0, dtype=np.float32)
    eps_np = rng.randn(1, 192, P_LEN - FLOW_HEAD).astype(np.float32)
    with torch.no_grad():
        ref = wrapper(torch.from_numpy(feats_np), torch.from_numpy(pitch_np),
                      torch.from_numpy(pitchf_np), torch.from_numpy(eps_np)).numpy()
    torch.randn_like = orig
    got = ort.InferenceSession(os.path.join(out_dir, "netg_parity.onnx")).run(
        ["audio"], {"feats": feats_np, "pitch": pitch_np, "pitchf": pitchf_np,
                    "eps": eps_np})[0]
    print("max abs diff", float(np.abs(ref - got).max()),
          "rms", float(np.sqrt((ref ** 2).mean())))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("cmd", choices=["contentvec", "rmvpe", "netg", "parity", "all"])
    ap.add_argument("--pth", default=os.path.expanduser("~/clear-mic/voice/models/open-fp231/Fp231.pth"))
    ap.add_argument("--out-dir", default="onnx-out")
    ap.add_argument("--opset", type=int, default=17)
    a = ap.parse_args()
    os.makedirs(a.out_dir, exist_ok=True)
    if a.cmd in ("contentvec", "all"):
        export_contentvec(a.out_dir, a.opset)
    if a.cmd in ("rmvpe", "all"):
        export_rmvpe(a.out_dir, a.opset)
    if a.cmd in ("netg", "all"):
        export_netg(a.pth, a.out_dir, a.opset)
        export_netg(a.pth, a.out_dir, a.opset, parity=True)
    if a.cmd == "parity":
        parity(a.pth, a.out_dir)


if __name__ == "__main__":
    main()
