<p align="center">
  <img src="assets/readme/murmur-banner.png" width="100%" alt="Murmur — Local Wayland Voice Dictation with a Clear Liquid-Glass Dynamic Island" />
</p>

<p align="center">
  Murmur is a local, offline voice-to-text dictation daemon for KDE Plasma on Wayland.<br>
  Press a global hotkey, speak naturally, and stream live text into any focused app beneath a clear liquid-glass Dynamic Island.
</p>

<p align="center">
  <a href="#installation"><img src="assets/readme/badge-plasma.png" height="38" alt="KDE Plasma 6.8+" /></a>&nbsp;
  <a href="#how-it-works"><img src="assets/readme/badge-wayland.png" height="38" alt="Wayland LayerShell + EIS" /></a>&nbsp;
  <a href="#benchmarks"><img src="assets/readme/badge-stt.png" height="38" alt="Local STT Parakeet v2" /></a>&nbsp;
  <a href="#privacy"><img src="assets/readme/badge-local.png" height="38" alt="100% Offline Rust + Qt6" /></a>
</p>

<br>

## <img src="https://api.iconify.design/material-symbols/water-drop-rounded.svg?color=%2356CCF2" width="24" height="24" valign="middle">&nbsp; Dynamic Island States

<p align="center">
  <img src="assets/readme/murmur-hud-states.png" width="100%" alt="Four Dynamic Island HUD states: Listening, Speaking, Finalizing, and Water-Drop Exit" />
</p>

Murmur's overlay isn't frosted blur — it's an optical clear-glass capsule (`murmur-ui` + `murmur_glass.so`) that samples the live desktop behind it, bends background edges with Snell's-law refraction and subtle RGB chromatic dispersion, ripples with an audio-reactive wave, and detaches into a falling water droplet when dictation finishes.

<br>

## <img src="https://api.iconify.design/material-symbols/category-rounded.svg?color=%2356CCF2" width="24" height="24" valign="middle">&nbsp; Features

<p align="center">
  <img src="assets/readme/murmur-features.png" width="100%" alt="Liquid Glass, Live Stream, Parakeet v2, Pre-AGC VAD, Wayland, Audio Cues, and 100% Offline" />
</p>

- **Liquid glass:** real-time KWin compositor refraction (`n = 1.46`) with Schlick Fresnel rim highlights and `310 ms` water-drop exit physics.
- **Live streaming:** `LocalAgreement-2` bounded two-word `BackSpace` revisions + `ei_text.utf8` injection directly into the focused app.
- **Parakeet v2:** local `nemo-parakeet-tdt-0.6b-v2` (`int8` ONNX, 6 threads) transcribes `~12.6s` of speech in `0.51s` on CPU with native casing and punctuation.
- **Pre-AGC VAD:** `~270 Hz` high-pass voice detection + gated software AGC (`-18 dBFS` target, `300 ms` pre-roll) prevents room-noise hallucinations.
- **Wayland native:** XDG `GlobalShortcuts` v2 (`Ctrl+Alt+Space`) and `RemoteDesktop` + `libei` input, with `murmur` CLI and `wl-copy` fallbacks.
- **Audio cues:** sub-second `48 kHz` warm pop (`0.24s`) and warm fade (`0.72s`) chimes via PipeWire (`pw-play`) with `400 ms` VAD cue blanking.
- **100% offline:** zero cloud APIs, zero accounts, zero telemetry — audio never leaves your machine.

<br>

## <img src="https://api.iconify.design/material-symbols/rocket-launch-rounded.svg?color=%2356CCF2" width="24" height="24" valign="middle">&nbsp; Installation

1. Ensure system dependencies are installed: Rust (`cargo`), Qt6 (`qmake6`, `qsb`, `LayerShellQt`), KDE Plasma `6.8+` (`extra-cmake-modules`, KWin dev headers), PipeWire (`pw-play`), `libei`, and `wl-clipboard`.
2. Download the quantized ONNX model snapshot [`istupakov/parakeet-tdt-0.6b-v2-onnx`](https://huggingface.co/istupakov/parakeet-tdt-0.6b-v2-onnx) into your Hugging Face cache (or set `MURMUR_MODEL_DIR`).
3. Build the daemon, overlay, and KWin refraction plugin, then launch with `./run.sh`.

<details>
<summary>Build from source</summary>
<br>

```bash
# 1. Build Rust daemon (murmurd) and CLI (murmur)
cargo build --release --manifest-path daemon/Cargo.toml

# 2. Build Qt6 QML + LayerShellQt Dynamic Island overlay (bakes .qsb shaders)
(cd ui/murmur-ui && qmake6 murmur-ui.pro && make -j"$(nproc)")

# 3. Build & install KWin clear-glass refraction plugin
cmake -S ui/murmur_glass -B ui/murmur_glass/build -DCMAKE_BUILD_TYPE=Release
cmake --build ui/murmur_glass/build -j"$(nproc)"
sudo cmake --install ui/murmur_glass/build
```

> **Note:** KWin loads effect plugins at compositor startup. After installing `murmur_glass.so` for the first time (or updating it), log out and back into your Plasma Wayland session so `kwin_wayland` loads the `.so` from disk. To install without `sudo`, pass `--prefix ~/.local` and include `~/.local/lib/qt6/plugins` in `QT_PLUGIN_PATH`.

</details>

<details>
<summary>First launch, shortcuts &amp; CLI</summary>
<br>

1. Run `./run.sh` to start `murmurd` and `murmur-ui` together.
2. On first launch, KDE asks you to approve:
   - **Global Shortcuts** (`Ctrl+Alt+Space` default toggle, persisted in `KGlobalAccel` across reboots).
   - **Remote Desktop** input permission (`PersistMode::ExplicitlyRevoked`, saved to `$XDG_STATE_HOME/murmur/remote_desktop_token`).
3. Press `Ctrl+Alt+Space` to start listening; if no speech arrives within `3.0s`, the pill gently fades out. Press again while speaking to finalize and commit any remaining words.

```bash
# Control a running murmurd instance via $XDG_RUNTIME_DIR/murmur.sock
./daemon/target/release/murmur toggle
./daemon/target/release/murmur cancel
./daemon/target/release/murmur quit

# Offline smoke inference & standalone HUD preview
./daemon/target/release/murmurd --smoke path/to/clip.wav
./ui/murmur-ui/murmur-ui --demo
```

</details>

<br>

## <img src="https://api.iconify.design/material-symbols/schema-rounded.svg?color=%2356CCF2" width="24" height="24" valign="middle">&nbsp; How it works

<p align="center">
  <img src="assets/readme/murmur-architecture.png" width="100%" alt="Murmur architecture: PipeWire audio and 270 Hz HP VAD feed murmurd Parakeet TDT v2 inference, streaming text over libei and 60 Hz HUD state over murmur.sock to murmur-ui and KWin murmur_glass.so" />
</p>

`murmurd` captures microphone audio over PipeWire (`cpal`), downmixes and resamples to `16 kHz` into a lock-free SPSC ring buffer, and evaluates a `~270 Hz` pre-AGC high-pass VAD before gating software AGC (`-18 dBFS`). Speech chunks (`800 ms` pause / `10s` soft / `15s` hard cap) run through `nemo128.onnx` and `Parakeet TDT 0.6B v2` (`ort`, 6 intra-op threads), while `LocalAgreement-2` emits live text revisions over `libei` (`wl-copy` fallback) and `30–60 Hz` NDJSON state/RMS events over `$XDG_RUNTIME_DIR/murmur.sock` to `murmur-ui` and `murmur_glass.so`.

See the [product spec](agents/_config/product-spec.md) and [IPC contract](agents/shared/ipc-contract.md) for exact protocol and state-machine details.

<br>

## <img src="https://api.iconify.design/material-symbols/speed-rounded.svg?color=%2356CCF2" width="24" height="24" valign="middle">&nbsp; Benchmarks

Measured locally on an `Intel Core i5-1335U` laptop CPU (no GPU/CUDA) with `int8` quantization (`threads=6`):

| Engine | Clip | Inference (med) | Local load | RSS | Notes |
| :--- | :---: | :---: | :---: | :---: | :--- |
| **`pv2` (`murmurd --smoke`, Rust `ort`)** | **`12.585s`** | **`0.506s`** | **`1.263s`** | **`1056 MB`** | **Live daemon idle `0.84s` load, `937 MB` RSS** |
| `pv2` (`parakeet-tdt-0.6b-v2`, `+15dB`) | `12.58s` | `0.567s` | `1.08s` | `1265 MB` | Clean casing, commas, `?`, zero post-processing |
| `pv3` (`parakeet-tdt-0.6b-v3`) | `11.56s` | `0.504s` | — | `1715 MB` | `+506 MB` RAM over `pv2`, weaker English punctuation |
| `faster-whisper` `tiny.en` | `11.56s` | `0.317s` | `0.70s` | `413 MB` | Misspelled proper nouns |
| `faster-whisper` `small.en` | `11.56s` | `1.559s` | `0.99s` | `989 MB` | ~2.6× slower than `pv2` |
| `faster-whisper` `large-v3-turbo` | `11.56s` | `15.985s` | — | `2336 MB` | Slower than real-time on CPU |

See [system-profile.md](agents/_config/system-profile.md) for the full microphone and threading sweep.

<br>

## <img src="https://api.iconify.design/material-symbols/terminal-rounded.svg?color=%2356CCF2" width="24" height="24" valign="middle">&nbsp; Built with

<p align="center">
  <img src="assets/readme/murmur-stack.png" width="100%" alt="Built with Rust + Tokio, Parakeet TDT v2 INT8 ONNX, Qt6 QML + LayerShellQt + QSB shaders, and KWin 6 C++23 OpenGL ES 3.2 effect" />
</p>

- **Daemon ([`daemon/`](daemon/)):** Rust 2024 edition (`tokio`, `ort`, `cpal`, `ashpd`, `reis`, `ringbuf`, `xkbcommon`).
- **HUD Overlay ([`ui/murmur-ui/`](ui/murmur-ui/)):** Qt6 QML + `LayerShellQt` + pre-compiled `.qsb` SDF fragment shaders.
- **Glass Refraction ([`ui/murmur_glass/`](ui/murmur_glass/)):** KDE KWin 6 C++23 OpenGL ES 3.2 effect (`GPL-2.0-or-later`).

<br>

## <img src="https://api.iconify.design/material-symbols/shield-lock-rounded.svg?color=%2356CCF2" width="24" height="24" valign="middle">&nbsp; Privacy

- **Zero network calls at runtime:** microphone capture, mel preprocessing, ONNX inference, and text injection all execute locally.
- **No accounts, no telemetry:** Murmur stores only your Wayland portal restore token in `$XDG_STATE_HOME/murmur/`.
- **Explicit portal consent:** global shortcuts and `libei` text injection go through `xdg-desktop-portal` (`PersistMode::ExplicitlyRevoked`) and can be revoked anytime in KDE System Settings.

<br>

## <img src="https://api.iconify.design/material-symbols/map-rounded.svg?color=%2356CCF2" width="24" height="24" valign="middle">&nbsp; Roadmap

<p align="center">
  <img src="assets/readme/murmur-roadmap.png" width="100%" alt="Roadmap: 0.1 Audio & STT, 0.2 Wayland Native, 0.3 Liquid Glass, Next QA & Packaging" />
</p>

- [x] Core PipeWire capture, `270 Hz` HP VAD, gated AGC, and `Parakeet TDT 0.6B v2` ONNX inference
- [x] XDG `GlobalShortcuts` v2 + `RemoteDesktop` / `libei` bounded `BackSpace` streaming
- [x] `LayerShellQt` Dynamic Island + KWin `murmur_glass.so` Snell refraction & water-drop exit
- [ ] Cross-app QA matrix (`Konsole`, `Firefox`, `Electron` / `XWayland`) and EIS disconnect recovery
- [ ] `install.sh`, `$PATH` / systemd user service setup, and GitHub Releases / Arch packaging
- [ ] Optional spoken punctuation commands and `<2s` local cleanup pass

Found a bug or testing on another compositor? [Open an issue](https://github.com/sid-trip/Murmur/issues) or inspect [`agents/issues.md`](agents/issues.md).

<br>

## <img src="https://api.iconify.design/material-symbols/handshake-rounded.svg?color=%2356CCF2" width="24" height="24" valign="middle">&nbsp; Acknowledgements

- [NVIDIA NeMo Parakeet TDT 0.6B v2](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v2) & [istupakov's ONNX export](https://huggingface.co/istupakov/parakeet-tdt-0.6b-v2-onnx): fast CPU speech recognition
- [onnx-asr](https://github.com/istupakov/onnx-asr): `nemo128.onnx` mel-spectrogram preprocessor
- [ort](https://github.com/pykeio/ort), [ashpd](https://github.com/bilelmoussaoui/ashpd), and [reis](https://github.com/ids1024/reis): Rust ONNX Runtime, XDG portals, and `libei` bindings
- [KDE KWin](https://invent.kde.org/plasma/kwin) & [LayerShellQt](https://invent.kde.org/plasma/layer-shell-qt): Wayland overlay and OpenGL ES compositor hooks
- [Bonevane/Bridge](https://github.com/Bonevane/Bridge): README layout and visual design inspiration

<br>

<div align="center">

[![GitHub](https://img.shields.io/badge/GitHub-0D1C3F?style=flat&logo=github&logoColor=white)](https://github.com/sid-trip/Murmur)

</div>

<p align="center">
  <sub>Made by <a href="https://github.com/sid-trip">Siddhant</a></sub>
</p>
