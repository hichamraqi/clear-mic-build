# Options beyond RVC v2 for live voice conversion (research, Dec 7 2026)

The owner knows RVC v2 from a friend's app and wants "the same style, higher quality, even if a bit slower", live, natural, good Arabic, with self-monitoring. This page lists what was found, with sources, and what each needs on his PC. Nothing here was heard on Windows. No listening test exists yet. The sandbox (2 GB RAM, 2 cores, no GPU) cannot run the heavy ones.

## What "better than RVC v2" can and cannot mean

No published head-to-head listening test between RVC v2 and the newer models was found. One comparison page says outright that it ran none (https://xportstudio.com/blog/seed-vc-vs-rvc). So "better" has to be decided by the owner's ears on his own Arabic voice. The plan below builds that test.

## The candidates

| Option | How it gets the target voice | Licence | Live latency (claimed by the project) | Arabic | Needs on the PC |
| --- | --- | --- | --- | --- | --- |
| RVC v2 (baseline) | Trains a model per target voice, about 10 minutes of clean audio recommended | MIT | 170 ms end to end, about 90 ms with ASIO devices | Not built for it. An open issue says the content encoder and base model are English and Chinese trained; users report it still works when trained on other languages (https://github.com/RVC-Project/Retrieval-based-Voice-Conversion-WebUI/issues/1679). Unverified for Arabic. | Real-time: 4 GB VRAM minimum, 6 GB+ recommended, 8 GB RAM, quad core (https://deepwiki.com/RVC-Project/Retrieval-based-Voice-Conversion-WebUI/1.2-system-requirements) |
| Seed-VC | Zero-shot: a 1 to 30 second reference clip, no training | GPL-3.0, repository archived Nov 21 2025 (https://github.com/Plachtaa/seed-vc, https://xportstudio.com/blog/seed-vc-vs-rvc) | About 300 ms algorithm plus about 100 ms device delay. Its table shows 430 ms and 150 ms per chunk on an RTX 3060 laptop GPU | Uses a multilingual XLSR encoder, which suggests it handles other languages better than RVC. Not measured here (sandbox too slow). | GPU strongly recommended. Do not bundle: GPL-3.0 and no future fixes. Fine as an outside test tool. |
| MeanVC2 | Zero-shot: a short reference clip | Apache-2.0 | 110 ms first packet, 40 ms chunks; RTF below 0.633 on one CPU core (https://github.com/ASLP-lab/MeanVC2) | Tested by the authors on Mandarin only. Our test on FLEURS Egyptian clips and on the owner's clip: voice changes well, much of the Arabic is lost (voice/bench/arabic-eval/README.md). | CPU only is enough. The project lists prebuilt Windows exes. |
| X-VC | Zero-shot, in a neural codec space | MIT code (https://github.com/Jerrister/X-VC). Weights and the GLM-4-Voice tokenizer licences were not checked. | Streaming mode exists; the repo prints a latency figure but states none in the README | Validated on English, Chinese and cross-lingual (https://arxiv.org/html/2604.12456v2). Arabic not stated. | Python and conda, GPU likely. Not run. |
| OpenVoice V2 converter | Zero-shot tone colour copy | MIT | Offline only | Keeps Arabic best of what we ran, but barely changes the voice (similarity to target 0.16 on the owner's clip) | CPU is enough, not live |

Other names seen in research results and not examined further: DualVC 3, StreamVC, Zero-VC, SynthVC, StyleStream (public weights exclude the style encoder to limit misuse).

## Recommendation

1. Run a short listening bench on the owner's PC with his own Arabic clip and one target voice that has written consent (his own is fine). Candidates: RVC v2 (his baseline), MeanVC2 (CPU, easiest), Seed-VC (GPU, as an outside tool only), X-VC if its weights licence allows. He listens blind and ranks naturalness, Arabic clarity and speed.
2. Ask him for his PC's GPU model and VRAM, and whether he uses ASIO. These decide which models are even possible live.
3. Product design that keeps the licences clean: Clear Mic keeps its frozen DSP path. The voice changer stays an optional separate engine that reads a voice pack (voice/VOICE-PACK.md) and talks to Clear Mic through a local pipe or a virtual cable, so a GPL or Python engine is never linked into the exe. With no pack selected nothing changes.
4. Live path plan for when a model is chosen: conversion on its own thread with a two-chunk buffer, a headphone monitor of the converted voice using the same headphone route as the music mixer, a latency readout in the status line, and a stop with a clear message if conversion falls behind real time (never a silent fall back to the raw mic; rule 7 in VOICE-PACK.md).
5. Consent: a target voice needs written consent in CONSENT.txt. Cloning someone else's voice without it is out of scope.

## Open points

- RVC v2 Arabic quality is unmeasured. Training one needs the PC or a GPU machine.
- Real latency, including the headphone monitor, can only be measured on his hardware.

## Free places to train an RVC voice, and ready-made voices (added Dec 7, evening)

The owner asked whether a free cloud environment can train the voice, and allowed ready-made community RVC voices for his own personal testing, on his responsibility. They are never shipped in the app or the repo. Facts below come from the providers' own pages unless marked.

| Place | What the free tier gives | Fit for RVC training | What it needs from him |
| --- | --- | --- | --- |
| Kaggle Notebooks | About 30 GPU hours a week, resets weekly; sessions up to 9 hours; accelerator is 2x T4 (the P100 was retired Sep 15 2026 per a Kaggle product-feedback thread). Docs: https://www.kaggle.com/docs/efficient-gpu-usage, https://www.kaggle.com/discussions/product-feedback/760497 | Best fit. Applio ships a Kaggle notebook (https://github.com/IAHispano/Applio/blob/932a5ddd/assets/Applio_Kaggle.ipynb) and public RVC v2 training notebooks exist. | His own Kaggle account, phone verification to unlock the GPU (stated by a third-party guide, not checked on Kaggle's page). He does it himself. The agent never uses his phone. |
| Google Colab free | No fixed allowance, no guaranteed GPU, a T4 only when available, at most 12 hours and often less (https://research.google.com/colaboratory/faq.html) | Possible, but two policy problems from Colab's own FAQ: "creating deepfakes" is disallowed on all runtimes, and on the free tier "bypassing the notebook UI to interact primarily via a web UI" is disallowed, which is how the Applio and RVC Colab notebooks work through a tunnel link. Risk of the runtime being cut or the account flagged. | A Google account. Not recommended as the first choice. |
| Lightning AI | Free tier with a one-off pool of GPU hours (pages disagree: 30, 50 or 80 hours depending on the page and phone verification), one free studio that restarts every 4 hours (https://lightning.ai/pricing, https://lightning.ai/docs/platform/build/ai-studio) | Works for training a few hours. After the free hours it is pay-as-you-go, so it must be watched: nothing paid without his explicit yes. | Account and phone verification by him. |
| Hugging Face ZeroGPU Spaces | A few minutes of GPU a day (https://huggingface.co/docs/hub/spaces-zerogpu) | Not for training. Only short demos. | Nothing useful for this. |

So: Kaggle is the real free option. Expect a first RVC v2 training on his voice to take roughly one to a few hours of GPU time (estimate from general RVC practice, not measured here). Needs from him: 10 or more minutes of clean recording of the target voice (his own is simplest), a Kaggle account with phone verification, and about an hour of his time to run a notebook the agent prepares.

Consent for cloud training: only upload recordings of his own voice or of someone who agreed in writing. A real person's voice without permission would also hit the Colab "deepfakes" rule.

### Ready-made community RVC voices (personal testing only)

- Allowed by the owner for his own tests, on his responsibility. Run on his own PC only, never uploaded to a cloud service, never added to Clear Mic, a voice pack, or the repo. voice/VOICE-PACK.md still requires CONSENT.txt and LICENSES.txt for anything the app loads, so such a voice cannot be a pack.
- Safety note (general knowledge, not checked in this session): RVC model files are PyTorch checkpoints and that format can carry code that runs when it loads. Download only from sources with a good track record, prefer files with a safetensors version, and test on a machine or account without his private files.
- Quality note: many shared voices are trained on audio of real people, often celebrities, without their consent. Using one for a private test is his choice; presenting a converted voice to others as that person is not something this project will build.
