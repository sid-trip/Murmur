# Murmur Stage 01 Architecture

Verified against KDE Plasma `6.8.4` (Wayland, `OpenGL ES 3.2` on Intel Iris Xe), `i5-1335U`, `rustc 1.99.0`, `Qt 6.12.1`.

## 1. Process Topology

Two long-lived processes plus an optional KWin refraction plugin, communicating over `$XDG_RUNTIME_DIR/murmur.sock`:

1. **`murmurd` (Rust daemon)**: Pins `pv2` ONNX sessions in RAM, captures PipeWire audio, runs AGC/VAD/chunking, listens for hotkeys, injects transcribed text, and drives the UI over the Unix socket.
2. **`murmur-ui` (~120-LOC C++ Qt6 host + QML + `.qsb` shaders)**: Built with `qmake6` + `make` + `g++` (`QT += quick network`, `LayerShellQtInterface`). Hosts QML `LayerShellQt.Window` and bridges `QLocalSocket` events to QML properties. Stays warm and hidden for `<5 ms` show latency. (Direct `qml6` CLI cannot be used because `/usr/lib/qt6/qml/QtNetwork` does not expose `QLocalSocket`.)
3. **`murmur_glass.so` (Optional companion KWin C++ `Effect`, ~150 LOC)**: Live background refraction for `scope == "murmur-pill"`.

---

## 2. Audio Capture, AGC, VAD & `pv2` Inference (`murmurd`)

- **Model (`pv2`)**: `istupakov/parakeet-tdt-0.6b-v2-onnx` (`int8`), already cached locally:
  - `nemo128.onnx` (`136 KB`, bundled from `onnx_asr` or matched pure-Rust mel; `nemo128.onnx` via `ort` recommended for zero drift)
  - `encoder-model.int8.onnx` (`607 MB`)
  - `decoder_joint-model.int8.onnx` (`9.3 MB`, 1025 token logits + 5 TDT duration logits `0..=4`, `<blk> = 1024`)
  - `vocab.txt` (`1025` SentencePiece tokens)
- **Runtime**: `ort = "2.0.0-rc.14"` using locally cached prebuilt `libonnxruntime.a` (`~/.cache/ort.pyke.io/...`), `intra_op_num_threads=6`, `inter_op_num_threads=1` (`~1.0–1.27 GB` RSS, `~0.40–0.60s` per utterance). No `cmake` needed.
- **Audio capture**: `cpal = { version = "0.18.2", features = ["pipewire"] }` (system `libpipewire-0.3`, `libspa-0.2`, `libclang.so.23.1.7` all present) -> `48kHz 2ch` to `16kHz` mono `f32` via lock-free SPSC `ringbuf`.
- **AGC + soft limiter**: Target `-18 dBFS` RMS (active only above `-50 dBFS` noise floor), max `+20 dB` gain, `50 ms` attack / `400 ms` release, `tanh` soft limiter at `-1.0 dBFS`. Fixes measured `-35 dB` laptop mic drop-outs without clipping.
- **State machine (UX #1)**:
  1. **Hotkey #1 (`Idle -> Listening`)**: Opens pill immediately, starts `3.0s` `no_speech_timer`, `400 ms` post-cue VAD blanking (ignores `start.wav` speaker echo), and `300 ms` pre-roll.
  2. **3s silence cooldown**: If `3.0s` elapses without VAD speech trigger, emit `dismiss` (`animation: "fade"`, `reason: "cooldown"`), inject nothing.
  3. **Speech (`Listening -> Speaking`)**: Prepend `300 ms` pre-roll; stream RMS level to UI. Pause of `>= 500 ms` (when segment `>= 0.8s`, or forced clean cut at `12s`) commits chunk to `InferenceWorker`.
  4. **Hotkey #2 (`Speaking -> Finalizing`)**: Stop capture immediately, flush remaining active segment (`>= 100 ms` / `1600` samples, zero-padded if short active speech), join `committed_chunks + tail` (`~150–450 ms` perceived latency), inject text, emit `dismiss` (`animation: "drop"`, `reason: "done"`).

---

## 3. KDE Plasma 6.8.4 Wayland Hotkeys & Text Injection

Zero missing system packages (`xdg-desktop-portal 1.22.2`, `xdg-desktop-portal-kde 6.8.4`, `libei 1.6.0`, `kglobalaccel`, `wl-clipboard 2.3.0` all installed).

- **App identity**: Install `dev.murmur.Murmur.desktop` in `~/.local/share/applications/` so portals persist grants across restarts.
- **Global Hotkeys**: `ashpd::desktop::global_shortcuts` (`GlobalShortcuts` v2; call `BindShortcuts` unconditionally on startup with `preferred_trigger("CTRL+ALT+space")` so `xdg-desktop-portal-kde` activates saved `kglobalaccel` bindings across reboots without popping a dialog when already bound), plus `murmur toggle` CLI subcommand writing to `$XDG_RUNTIME_DIR/murmur.sock`.
- **Text Injection**: `ashpd::desktop::remote_desktop` (`PersistMode::ExplicitlyRevoked` + saved `restore_token` in `$XDG_STATE_HOME/murmur/remote_desktop_token`) + `reis` (`libei` client via `connect_to_eis()`), preferring `ei_text.utf8` with `ei_keyboard` XKB and `wl-copy` (`ext_data_control_manager_v1`) fallbacks.

---

## 4. Liquid-Glass Dynamic Island & Water-Drop UI (`murmur-ui`)

All Qt6/LayerShell/CMake packages (`qt6 6.12.1`, `layer-shell-qt 6.8.4`, `/usr/lib/qt6/bin/qsb`, `cmake 4.5.2`, `extra-cmake-modules`, `vulkan-headers`) are installed; `murmur-ui` builds via `qmake6` and `murmur_glass.so` builds via CMake.

- **Layer-shell surface**: `org.kde.layershell` (`LayerOverlay`, `AnchorTop`, `KeyboardInteractivityNone`, `activateOnShow: false`, `scope: "murmur-pill"`). Transparent surface taller than resting pill (`320x120` logical px for a `~44px` pill) with off-surface click-through `QRegion` mask so water-drop exit never clips.
- **Clear warping glass (Locked: `murmur_glass.so` + `murmur-ui`)**:
  - **Companion KWin Effect (`murmur_glass.so`)**: `KWin::Effect` matching `scope == "murmur-pill"`. Blits background framebuffer (`GLFramebuffer::blitFromRenderTarget` / `blitFromFramebuffer`), draws the window into an offscreen FBO with identity `WindowPaintData`, and runs a Snell's-law convex lens + chromatic dispersion GLSL ES 3.20 shader using screen-space UV transforms and multi-ring `glassMask` silhouette normals (no Kawase blur). `murmur-ui` paints Fresnel rim highlights, audio-reactive wave, and the `.qsb` water-drop exit shader on top.
  - **Graceful Fallback**: `murmur-ui` still runs out-of-process with specular Fresnel glass + water-drop exit if `murmur_glass.so` is unloaded (e.g. after a Plasma update).
- **Audio feedback (`< 1.0s`)**: Bundled `assets/sounds/start.wav` (`0.240s`) and `assets/sounds/end.wav` (`0.720s`) (`48kHz` PCM) played asynchronously via `/usr/bin/pw-play` on `hotkey` start and completed dictation `dismiss`.

---

## 5. System Dependencies & Build Status

- **Missing packages**: **None** (`cmake`, `extra-cmake-modules`, and `vulkan-headers` installed).
- **Stage 02–04 status**: Implemented and verified in `daemon/`, `ui/`, and `run.sh`; see `stages/02_backend_daemon/output/backend-report.md`, `stages/03_liquid_glass_ui/output/ui-report.md`, and `stages/04_integration_qa/output/qa-report.md`.
