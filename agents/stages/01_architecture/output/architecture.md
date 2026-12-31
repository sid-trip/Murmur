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
  1. **Hotkey #1 (`Idle -> Listening`)**: Opens pill immediately, starts `3.0s` `no_speech_timer` + `300 ms` pre-roll.
  2. **3s silence cooldown**: If `3.0s` elapses without VAD speech trigger, emit `dismiss_drop` (`reason: "cooldown"`), inject nothing.
  3. **Speech (`Listening -> Speaking`)**: Prepend `300 ms` pre-roll; stream RMS level to UI. Pause of `>= 500 ms` (when segment `>= 0.8s`, or forced clean cut at `12s`) commits chunk to `InferenceWorker`.
  4. **Hotkey #2 (`Speaking -> Finalizing`)**: Stop capture immediately, flush remaining active segment (`>= 100 ms` / `1600` samples, zero-padded if short active speech), join `committed_chunks + tail` (`~150–450 ms` perceived latency), inject text, emit `dismiss_drop` (`reason: "done"`).

---

## 3. KDE Plasma 6.8.4 Wayland Hotkeys & Text Injection

Zero missing system packages (`xdg-desktop-portal 1.22.2`, `xdg-desktop-portal-kde 6.8.4`, `libei 1.6.0`, `kglobalaccel`, `wl-clipboard 2.3.0` all installed).

- **App identity**: Install `dev.murmur.Murmur.desktop` in `~/.local/share/applications/` so portals persist grants across restarts.
- **Global Hotkeys**: `ashpd::desktop::global_shortcuts` (`GlobalShortcuts` v2; call `ListShortcuts` before `BindShortcuts` to avoid re-opening the KDE dialog on startup), plus `murmur toggle` CLI subcommand writing to `$XDG_RUNTIME_DIR/murmur.sock`.
- **Text Injection**: `ashpd::desktop::remote_desktop` (`PersistMode::PersistUntilRevoked` + saved `restore_token` in `~/.local/state/murmur/remote_desktop_token`) + `reis` (`libei` client via `connect_to_eis()`).
  - Stage 02 spike: verify `ei_keyboard` (EIS XKB keycodes) vs `ei_text.utf8` (`KWin::InputMethod::sendText`) / `ei_text.keysym` across Konsole, Kitty, Alacritty, Firefox, and Electron/XWayland. Keep `uinput` or `wl-copy` (`ext_data_control_manager_v1`) only as explicit fallback.

---

## 4. Liquid-Glass Dynamic Island & Water-Drop UI (`murmur-ui`)

All Qt6/LayerShell packages (`qt6 6.12.1`, `layer-shell-qt 6.8.4`, `/usr/lib/qt6/bin/qsb`) are installed; no `cmake` needed for `murmur-ui`.

- **Layer-shell surface**: `org.kde.layershell` (`LayerOverlay`, `AnchorTop`, `KeyboardInteractivityNone`, `activateOnShow: false`, `scope: "murmur-pill"`). Transparent surface taller than resting pill (e.g., `120px` tall for a `44px` pill) with empty input mask so click-through works and water-drop exit never clips.
- **Clear warping glass (Locked: `murmur_glass.so` + `murmur-ui`)**:
  - **Companion KWin Effect (`murmur_glass.so`)**: ~150-LOC `KWin::Effect` matching `scope == "murmur-pill"`. Blits background framebuffer (`GLFramebuffer::blitFromFramebuffer`) and runs a Snell's-law convex lens + subtle chromatic dispersion GLSL ES 3.20 shader (no Kawase blur). `murmur-ui` paints Fresnel rim highlights, audio-reactive wave, and the `.qsb` water-drop exit shader (`dropProgress` 0..1 gravity + pinch-off) on top. Requires `cmake` + `extra-cmake-modules` (`sudo pacman -S cmake extra-cmake-modules`); test first in nested `kwin_wayland`.
  - **Graceful Fallback**: `murmur-ui` still runs out-of-process with specular Fresnel glass + water-drop exit if `murmur_glass.so` is unloaded (e.g. after a Plasma update).
- **Audio feedback (`< 1.0s`)**: Embedded/bundled `.wav` micro-sounds (`48kHz` PCM) — short notification-style start cue and fading water/air end cue — played asynchronously via `cpal` PipeWire output (or `/usr/bin/pw-play`) on `hotkey` start and `dismiss`.

---

## 5. Missing Packages & Stage 02 Validation Checklist

- **Missing for Core (`murmurd` + `murmur-ui`)**: **None.**
- **Missing for locked KWin Effect (`murmur_glass.so`)**: `cmake`, `extra-cmake-modules`.
- **Stage 02 early checks**:
  1. Confirm `ort 2.0.0-rc.14` links cached `libonnxruntime.a` with `gcc 16` / `clang 23` (fallback: `load-dynamic`).
  2. Confirm `cpal 0.18.2` PipeWire capture handles `echo_cancel_source` vs `HiFi__Mic1__source` cleanly.
  3. Run 50-line `ashpd` + `reis` EIS typing test across Konsole, Firefox, and Electron/XWayland.
