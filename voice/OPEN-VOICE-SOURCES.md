# Open-licence voice sources (research, 2026-12-08). No voice downloaded or trained yet.

Rule from the owner: free, openly licensed only (CC0, CC BY and similar). Record source, licence and consent status per voice in the pack's LICENSES.txt and CONSENT.txt. No real person's voice without a clear open licence. Nothing paid.

| Category | Source | Licence | Language | Status |
| --- | --- | --- | --- | --- |
| Women, Arabic | Common Voice Scripted Speech 26.0, Arabic (Female), https://mozilladatacollective.com/datasets/cmrv0fgp00022nu077cdkkcny (185 MB) | CC0-1.0 (read on the page) | Arabic | Verified licence. Not downloaded. |
| Men, Arabic | Common Voice Scripted Speech 26.0, Arabic (Male), https://mozilladatacollective.com/datasets/cmrv0f62m001wnu077iwrjbbo (236 MB) | CC0-1.0 (read on the page) | Arabic | Verified licence. Not downloaded. |
| Elders, Arabic | Same Common Voice Arabic data, filter the TSV by the age field (seventies and above) | CC0-1.0 | Arabic | Age field present in Common Voice TSVs; enough clean audio per speaker is unverified. |
| Men and women, English | CSTR VCTK 0.92, https://datashare.ed.ac.uk/items/30e7453c-9ea8-48b4-8e18-f96d0dc62928 (110 speakers) | CC BY 4.0 (Hugging Face card says cc-by-4.0) | English accents | Licence text on Edinburgh DataShare still to read at download. |
| Arabic, mixed | OpenSLR SLR108 MediaSpeech, http://openslr.org/108/ | CC BY 4.0 (info.txt) | Arabic | Media speech, speakers unnamed; check each speaker is usable. |
| Arabic, MSA | OpenSLR SLR46 Tunisian MSA, https://openslr.org/46/ | Apache 2.0 (search excerpt, page not fetched) | Arabic | Licence to confirm. |
| Children | Samromur Children 21.09 (Reykjavik University), https://repository.clarin.is/repository/xmlui/handle/20.500.12537/185 | CC BY 4.0 (read on the page) | Icelandic | Verified licence. Children data, see the caveat below. |

No open-licence Arabic children's corpus was found. Common Voice has no children. The only child source found is Icelandic.

## Caveats
- A CC0 or CC BY licence covers use of the recordings. The speakers did not agree one by one to a voice-cloning product. Use speakers by ID only, never by name, never imitate a named person, and keep the licence and consent lines in each pack. Children: the owner should decide whether to ship a child voice model at all.
- One voice needs a few minutes to tens of minutes of clean audio from ONE speaker plus an RVC training run on a GPU (about 1 hour on a Colab T4 for his own). Colab's free terms limit some uses (see https://research.google.com/colaboratory/faq.html); training on public data is not the same as his own recording and needs a check before I start.
- The pretrained base used for training (Applio default RVC v2 40 kHz) has no confirmed licence yet.
- Quality for Arabic conversion has not been listened to.

## Update 2026-12-08 00:16: ready-made trained models only (no training by us)

Owner's clarification: only already-trained RVC voice models with a clear open licence.

| Category | Model source | Licence as stated | Files | Notes |
| --- | --- | --- | --- | --- |
| Women (7 speakers + 1 combined), English | https://huggingface.co/Nekochu/RVC-VCTK_Voice-sample, folder F/ (p231, p238, p249, p262, p280, p323, p340, All_F) | Model card and Hugging Face metadata: apache-2.0. Training data VCTK is CC BY 4.0 (attribution needed, to confirm at the DataShare page). | .pth 55 MB each plus .index | RVC v2 trained with RVC WebUI (250 epochs). Index files are big; skip them for shipping (RAM). Not downloaded. |
| Men (3 speakers + 1 combined), English | same repo, folder M/ (p226, p274, p311, ALL_M) | same | same | Not downloaded. |
| Women, men, child-like (5 voices, 40 kHz, MIT) | https://sites.google.com/view/rvc-commonvoice/ (trained on part of Common Voice, CC0) | MIT, stated on the page | 242 MB zip (female x2, male x2, "child-like" x1) | Japanese-oriented, RVC 256-dim (v1). Zip download link is behind the Google Site, not fetched. Child-like label is the author's own, with a question mark. |
| Elders | none found | n/a | n/a | Not covered. |
| Children (real child) | none found ready-made | n/a | n/a | Only the "child-like" voice above. |

Open before shipping any of them: confirm the VCTK attribution text, confirm each file loads in our converter (v1 vs v2 models), listen to quality, record source + licence + consent line per voice in that pack's LICENSES.txt and CONSENT.txt. VCTK speakers are real volunteers who released their recordings under CC BY 4.0; the models do not name them, and we label voices by speaker ID only.
