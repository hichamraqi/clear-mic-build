# Train or test an RVC v2 voice on the owner's own PC

Status: written from public docs, NOT run on real Windows. Marked "Unverified on real Windows".
Why: free cloud GPUs refused the owner's phone numbers (Kaggle, Lightning), molab sign-ups are closed (D-11 context in REPORT.md). Nothing here uses the cloud, so no voice leaves the PC.

## 0. What you need
- Windows 10/11, NVIDIA GPU with 6 GB VRAM or more (8 GB+ better), recent NVIDIA driver. No NVIDIA GPU: training is too slow, skip to section 4.
- 15 GB free disk. Internet only for the one-time download of the tool and base models.
- Tool: Applio (open source RVC front end with a web UI on localhost). Alternative: RVC-WebUI. Check each project's licence page before use.
- Personal tests only. Never bundle a real person's voice in the app or repo.

## 1. Install (once)
1. Download the latest Applio release from its GitHub page (github.com/IAHispano/Applio). Unzip to a short path, e.g. C:\Applio.
2. Run the installer script it ships (install .bat). It sets up Python and the packages.
3. Start it with the run .bat. A page opens at http://127.0.0.1:6969. NVDA reads it, but the page is a Gradio app: check each control has a label before relying on it.

## 2. Use a ready-made voice (no training), personal test
1. Open the Download tab, paste the model's .zip link (a .pth file, optionally an .index file).
2. Open Inference, pick the model, choose Pitch 0 for the same-gender voice. Use f0 method rmvpe.
3. Record a short clip, convert, listen. Do not use these models in anything shared.

## 3. Train a voice (only the owner's own voice, or a voice with written consent)
1. Record 10 to 20 minutes of clean speech: quiet room, one mic, no music, no reverb. Arabic and French mixed is fine. Save WAV 44.1 kHz or 48 kHz mono.
2. In Applio: Train tab. Model name. Sample rate 40k. Preprocess dataset, then Extract (f0 method rmvpe, embedder contentvec).
3. Training settings to start: batch size 8 (lower to 4 if out-of-memory), save every 10 epochs, total 200 to 300 epochs, "save only latest" off. Pretrained: default v2 base.
4. Click Start training. About 1 to 2 hours on an 8 GB card for 15 minutes of audio (estimate).
5. Click Generate index (improves likeness, 0.5 to 0.75 index rate later).
6. Test in Inference with a held-out sentence. If it sounds robotic or breathy, try an earlier epoch (more epochs can overfit).

## 4. Live use with low delay (later)
Applio does not run live conversion by itself in its main page. For live use, RVC-WebUI ships a "go-realtime-gui" that reads a mic and writes a virtual output. Its delay depends on the GPU, block size and the extra crossfade. Expected 200 to 400 ms on a mid GPU (estimate, not measured). Clear Mic itself would take its output as an input device: no code change, DSP stays frozen.

## 5. Things to tell me after testing
GPU model and VRAM, Windows version, whether the output sounds like the target in Arabic, the delay he feels, any control NVDA cannot read.

## Sources (read, not run)
Applio and RVC-WebUI project pages and docs; see voice/BEYOND-RVC.md for the research links.
