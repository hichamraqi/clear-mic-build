# DPDFNet — third-party notice

This app can run DPDFNet noise suppression as an alternative to DeepFilterNet3.

- Model: DPDFNet (profiles `dpdfnet2_48khz_hr`, and `dpdfnet8_48khz_hr` when its weights file is present)
- Source: https://huggingface.co/Ceva-IP/DPDFNet
- Authors: Daniel Rika, Nino Sapir, Ido Gus (Ceva-IP)
- Code: https://github.com/ceva-ip/DPDFNet
- License of the weights and the code: Apache License 2.0 (full text below reference)
- Paper: "DPDFNet: Boosting DeepFilterNet2 via Dual-Path RNN", https://arxiv.org/abs/2512.16420 —
  the paper itself is licensed CC BY-NC-ND and is **not** copied or redistributed here; only cited.

The weights shipped with this app (`app/dpdfnet2_48khz_hr.onnx`) are redistributed unmodified under
Apache-2.0. Changes made by this app: none to the model. The model is loaded through ONNX Runtime
(Microsoft, MIT licence, https://github.com/microsoft/onnxruntime); on Windows `onnxruntime.dll` is
shipped next to the executable and loaded at run time.

The evaluation audio used by the tests (`app/tests/fixtures/dpdfnet_noisy_1s.f32` and
`dpdfnet_clean_1s.f32`) comes from the authors' evaluation set,
https://huggingface.co/datasets/Ceva-IP/DPDFNet_EvalSet (Apache-2.0), 1 second of
`arabic_office_snr10_rt60none_0`, resampled to 48 kHz.

Apache License 2.0: https://www.apache.org/licenses/LICENSE-2.0
