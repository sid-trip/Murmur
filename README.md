<p align="center">
  <a href="#what-it-does">Overview</a> &middot; <a href="#hud-lifecycle">HUD</a> &middot; <a href="#setup">Setup</a> &middot; <a href="#how-it-works">Architecture</a> &middot; <a href="#benchmarks">Benchmarks</a> &middot; <a href="#roadmap">Roadmap</a>
</p>

![Murmur hero preview showing the liquid-glass Dynamic Island floating over a focused Wayland editor](assets/readme/hero.png)

Murmur listens from your microphone, runs NVIDIA Parakeet TDT 0.6B v2 (`int8` ONNX) locally on CPU, and types words into whichever Wayland or XWayland window currently has focus. A Qt6 LayerShell overlay and a companion KWin OpenGL ES effect render a clear liquid-glass pill at the top of the screen while you speak.

Everything runs offline on your machine. There are no accounts, background uploads, or cloud API keys.

## What it does

- **Global toggle (`Ctrl+Alt+Space`)**: press once via XDG `GlobalShortcuts` v2 to start listening, or run `murmur toggle` over the local Unix socket.
- **Clear glass HUD**: `murmur-ui` (`LayerShellQt`) and `murmur_glass.so` (`KWin`) refract the desktop behind the capsule with Snell's law (`n = 1.46`) and subtle RGB edge dispersion instead of frosted blur.
- **Live text edits**: `LocalAgreement-2` streams words as you speak using bounded two-word `BackSpace` revisions and `ei_text.utf8` chunks over `libei`, with `wl-copy` as fallback.
- **Noise-gated capture**: a `270 Hz` high-pass VAD runs ahead of gated AGC (`-18 dBFS` target, `300 ms` pre-roll) so quiet speech is boosted without turning room noise into phantom words.
- **Sub-second chimes**: `start.wav` (`0.24s`) and `end.wav` (`0.72s`) play over PipeWire (`pw-play`) with `400 ms` post-cue VAD blanking.

## HUD lifecycle

![Four stages of the Murmur HUD: Listen, Speak, Finalize, and Drop](assets/readme/lifecycle.png)

1. **Listen**: opens with a quiet cool-aqua wave. If no speech starts within `3.0s`, the pill fades out.
2. **Speak**: widens smoothly with voice activity (`RMS` and `VAD`) while `murmurd` streams live revisions.
3. **Finalize**: compacts when you press the hotkey again or pause, flushes any trailing audio (`>= 100 ms`), and commits the remaining text.
4. **Drop**: contracts at the center and detaches into a falling water droplet (`310 ms`) before hiding at zero idle GPU cost.

## Setup

### Requirements

- KDE Plasma `6.8+` on Wayland (`kwin_wayland`, `extra-cmake-modules`, KWin dev headers)
- Rust toolchain (`cargo`, `rustc`)
- Qt6 (`qmake6`, `qsb`, `LayerShellQt`)
- PipeWire (`pw-play`), `libei`, and `wl-clipboard` (`wl-copy`)
- Quantized ONNX model files from [`istupakov/parakeet-tdt-0.6b-v2-onnx`](https://huggingface.co/istupakov/parakeet-tdt-0.6b-v2-onnx) in your Hugging Face cache (or pointed to by `MURMUR_MODEL_DIR`)

### Build and run

```bash
# 1. Build the Rust daemon (murmurd) and CLI client (murmur)
cargo build --release --manifest-path daemon/Cargo.toml

# 2. Build the Qt6 QML overlay (compiles .vert/.frag shaders with qsb)
(cd ui/murmur-ui && qmake6 murmur-ui.pro && make -j"$(nproc)")

# 3. Build and install the KWin glass effect
cmake -S ui/murmur_glass -B ui/murmur_glass/build -DCMAKE_BUILD_TYPE=Release
cmake --build ui/murmur_glass/build -j"$(nproc)"
sudo cmake --install ui/murmur_glass/build

# 4. Launch murmurd and murmur-ui together
./run.sh
```

> KWin loads effect plugins when the compositor starts. After installing `murmur_glass.so` for the first time (or rebuilding it), log out and back into Plasma Wayland so `kwin_wayland` picks up the `.so` from disk. To install without `sudo`, pass `--prefix ~/.local` and add `~/.local/lib/qt6/plugins` to `QT_PLUGIN_PATH`.

<details>
<summary>First launch permissions and CLI commands</summary>

On first run, KDE asks for two XDG portal approvals:

1. **Global Shortcuts**: binds `Ctrl+Alt+Space` for `dev.murmur.Murmur` and keeps it active in `KGlobalAccel` across reboots.
2. **Remote Desktop**: grants `libei` keyboard input (`PersistMode::ExplicitlyRevoked`) and saves a restore token under `$XDG_STATE_HOME/murmur/remote_desktop_token`.

CLI and testing commands:

```bash
# Control a running daemon via $XDG_RUNTIME_DIR/murmur.sock
./daemon/target/release/murmur toggle
./daemon/target/release/murmur cancel
./daemon/target/release/murmur quit

# Test ONNX transcription on a WAV file
./daemon/target/release/murmurd --smoke path/to/audio.wav

# Preview the HUD animation cycle without starting murmurd
./ui/murmur-ui/murmur-ui --demo
```

</details>

## How it works

![Murmur pipeline from PipeWire microphone through murmurd ONNX inference to libei text input and KWin glass rendering](assets/readme/pipeline.png)

1. **Audio capture**: `cpal` reads from PipeWire, downmixes to mono `16 kHz`, and writes frames into a single-producer single-consumer ring buffer (`ringbuf`).
2. **VAD and chunking**: `VadHighPass` filters low-frequency rumble around `270 Hz` before `Agc` normalizes quiet speech to `-18 dBFS`. The state machine splits speech on `800 ms` pauses (`10s` soft cap, `15s` hard cap) and trims trailing silence.
3. **Inference and text diffing**: `ParakeetEngine` (`ort`, `6` intra-op threads) runs `nemo128.onnx`, `encoder-model.int8.onnx`, and `decoder_joint-model.int8.onnx`. `StreamDiff` compares hypotheses with `LocalAgreement-2` and emits bounded `BackSpace` edits plus `254`-byte `ei_text.utf8` chunks.
4. **Overlay IPC**: `murmurd` broadcasts `state`, `level` (`30` to `60 Hz` RMS/VAD), `dismiss`, and `error` events as newline-delimited JSON over `$XDG_RUNTIME_DIR/murmur.sock`.

Further technical specs live in [`agents/_config/product-spec.md`](agents/_config/product-spec.md) and [`agents/shared/ipc-contract.md`](agents/shared/ipc-contract.md).

## Benchmarks

Measured locally on an `Intel Core i5-1335U` laptop CPU (`int8`, `threads=6`, no GPU):

| Engine | Clip | Inference (median) | Model load | RSS | Notes |
| :--- | :---: | :---: | :---: | :---: | :--- |
| **`pv2` (`murmurd --smoke`, Rust `ort`)** | **`12.585s`** | **`0.506s`** | **`1.263s`** | **`1056 MB`** | **Live daemon idle: `0.84s` load, `937 MB` RSS** |
| `pv2` (`parakeet-tdt-0.6b-v2`, `+15dB`) | `12.58s` | `0.567s` | `1.08s` | `1265 MB` | Clean casing, commas, and question marks |
| `pv3` (`parakeet-tdt-0.6b-v3`) | `11.56s` | `0.504s` | n/a | `1715 MB` | `+506 MB` RAM over `pv2`, weaker punctuation |
| `faster-whisper` `tiny.en` | `11.56s` | `0.317s` | `0.70s` | `413 MB` | Dropped proper nouns in testing |
| `faster-whisper` `small.en` | `11.56s` | `1.559s` | `0.99s` | `989 MB` | About `2.6x` slower than `pv2` |
| `faster-whisper` `large-v3-turbo` | `11.56s` | `15.985s` | n/a | `2336 MB` | Slower than real-time on CPU |

Full microphone measurements and thread sweeps are in [`agents/_config/system-profile.md`](agents/_config/system-profile.md).

## Stack

| Part | Location | Implementation |
| :--- | :--- | :--- |
| Daemon and CLI | [`daemon/`](daemon/) | Rust 2024 (`tokio`, `ort`, `cpal`, `ashpd`, `reis`, `ringbuf`, `xkbcommon`) |
| Speech model | [`assets/models/`](assets/models/) | `nemo128.onnx` preprocessor + `parakeet-tdt-0.6b-v2` (`int8` ONNX) |
| Overlay HUD | [`ui/murmur-ui/`](ui/murmur-ui/) | Qt6 QML, `LayerShellQt`, pre-compiled `.qsb` fragment shaders |
| Glass effect | [`ui/murmur_glass/`](ui/murmur_glass/) | KDE KWin 6 C++23 plugin (`OpenGL ES 3.2`, `GPL-2.0-or-later`) |

## Roadmap

- [x] PipeWire capture, `270 Hz` high-pass VAD, gated AGC, and Parakeet TDT v2 inference
- [x] XDG `GlobalShortcuts` v2 and `RemoteDesktop` / `libei` `BackSpace` streaming
- [x] `LayerShellQt` Dynamic Island and KWin `murmur_glass.so` refraction effect
- [ ] Cross-app QA across Konsole, Firefox, and Electron / XWayland windows
- [ ] `install.sh`, `$PATH` / systemd user service, and release packaging
- [ ] Optional spoken punctuation commands and local cleanup pass

See [`agents/issues.md`](agents/issues.md) for current notes and open items, or [open an issue](https://github.com/sid-trip/Murmur/issues).

## Credits

- [NVIDIA NeMo Parakeet TDT 0.6B v2](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v2) and [istupakov's ONNX export](https://huggingface.co/istupakov/parakeet-tdt-0.6b-v2-onnx)
- [onnx-asr](https://github.com/istupakov/onnx-asr) (`nemo128.onnx`)
- [ort](https://github.com/pykeio/ort), [ashpd](https://github.com/bilelmoussaoui/ashpd), and [reis](https://github.com/ids1024/reis)
- [KDE KWin](https://invent.kde.org/plasma/kwin) and [LayerShellQt](https://invent.kde.org/plasma/layer-shell-qt)

<p align="center">
  <sub>Built by <a href="https://github.com/sid-trip">Siddhant</a></sub>
</p>
