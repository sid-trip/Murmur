# System Profile & Benchmarks (Layer 3)

## Target Machine (Measured)

- **OS / Session**: Linux `x86_64`, Wayland, KDE Plasma (`plasmashell 6.8.4`).
- **CPU**: `13th Gen Intel(R) Core(TM) i5-1335U` (10 cores, 12 threads, `avx2`, `avx_vnni`).
- **RAM**: `15Gi` total.
- **GPU**: `Intel(R) Iris(R) Xe Graphics (RPL-U)`, Mesa Vulkan `1.4.363` (no NVIDIA/CUDA).
- **Mic**: `alsa_input.pci-0000_00_1f.3-platform-skl_hda_dsp_generic.HiFi__Mic1__source`.
- **Toolchains installed**: `rustc 1.99.0`, `cargo 1.99.0`, `cmake 4.5.2`, `extra-cmake-modules` (`6.30.0`), `vulkan-headers` (`1.4.370`), `qml6`, `qmake6`, `gcc 16.2.1`, `clang 23.1.7`, `pkg-config`, `ffmpeg`, `uv`, `Python 3.14.10`.

## Audio Pipeline Requirement

Across three real mic recordings (`16000 Hz`, mono, `pcm_s16le`):
- `mean_volume`: `-35.1 dB` to `-31.8 dB`
- `max_volume`: `-19.1 dB` to `-15.0 dB`

On the `9.21s` clip, raw audio caused `pv2` to drop the second sentence, while `+15dB` gain recovered the full transcript (`0.394s` min infer). Software **AGC / soft peak normalization** (without clipping louder speech) is required before VAD and STT.

## STT Benchmark Results (`int8`, `threads=6`)

| Model | Clip | Raw (med) | +15dB (med) | Local load | RSS | Notes |
|---|---|---|---|---|---|---|
| `pv2` (`murmurd --smoke`, Rust `ort`) | `12.585s` | `0.506s` | — | `1.263s` | `1056 MB` | Live daemon idle `0.84s` load, `937 MB` RSS |
| `pv2` (`nemo-parakeet-tdt-0.6b-v2`, Python) | `9.21s` | — | `0.407s` (`0.394s` min) | `0.70s` | `994 MB` | Raw dropped 2nd sentence; `+15dB` recovered full text |
| `pv2` (`nemo-parakeet-tdt-0.6b-v2`, Python) | `11.56s` | `0.651s` | `0.604s` | `1.42s` | `1209 MB` | Best casing & punctuation on both |
| `pv2` (`nemo-parakeet-tdt-0.6b-v2`, Python) | `12.58s` | `0.484s` | `0.567s` | `1.08s` | `1265 MB` | Clean `"UI"`, commas, `?`, zero post-processing |
| `fw:tiny.en` | `11.56s` | `0.317s` | `0.317s` | `0.70s` | `413 MB` | Missed `"Siddhant"` on 1st clip (`"Siddharnt"`) |
| `fw:base.en` | `11.56s` | `0.623s` | `0.607s` | `0.63s` | `519 MB` | Misheard `"your day"` as `"it day"` |
| `fw:small.en` | `11.56s` | `1.559s` | `1.596s` | `0.99s` | `989 MB` | ~2.6x slower than `pv2` |
| `fw:large-v3-turbo` | `11.56s` | `15.985s` | `15.984s` | — | `2336 MB` | Slower than real-time on CPU |
| `nemo-parakeet-tdt-0.6b-v3` | `11.56s` | `0.504s` | `0.572s` | — | `1715 MB` | `+506 MB` RAM over `pv2`, weaker English punctuation |

**Thread note (`pv2`)**: `threads=4` (`0.401s`) and `threads=6` (`0.407s`, `994 MB`) halved latency vs `None` (`0.781s`, `1221 MB`); `threads=8` regressed (`0.739s`).
