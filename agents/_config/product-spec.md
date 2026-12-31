# Product Spec (Layer 3)

## Locked Decisions

- **Backend language**: Rust (`cargo` / `rustc`).
- **Frontend UI**: Qt6 QML.
- **Primary STT model (`pv2`)**: `nemo-parakeet-tdt-0.6b-v2` (`int8` ONNX, `intra_op_num_threads=6`, `inter_op_num_threads=1`).
- **UX & Visual Target (#1)**:
  1. Pressing the global hotkey starts listening and transcribing immediately.
  2. If no speech is detected, the pill stays on screen for a **3-second cooldown**, then dismisses.
  3. Pressing the hotkey again while active stops transcription and **keeps/outputs whatever has already been transcribed** into the active focused app.
  4. **Dynamic Island HUD**: floating pill with a **clear liquid-glass finish** (not frosted blur) that warps/refracts the colors and background behind the pill via companion KWin effect (`murmur_glass.so`) + `layer-shell-qt` QML.
  5. **Exit animation**: when finished, the pill drops away like a drop of water.
  6. **Audio cues (sub-1s, locked)**: `assets/sounds/start.wav` (`start_01_warm_pop.wav`, `0.240s`, `48000Hz`) on start; `assets/sounds/end.wav` (`end_02_warm_fade.wav`, `0.720s`, `48000Hz`) on end.
- **Global hotkey**: XDG `GlobalShortcuts` v2 (`toggle`, default `Ctrl+Alt+Space`, `bind_shortcuts` called unconditionally on startup so `kglobalaccel` activates saved bindings across reboots) + `murmur toggle` CLI over `$XDG_RUNTIME_DIR/murmur.sock`.
- **Text injection**: `ashpd::desktop::remote_desktop` (`PersistMode::ExplicitlyRevoked` + restore token) + `reis` (`libei`), with `wl-copy` fallback.
- **VAD & chunking**: Software AGC (`-18 dBFS` target, `tanh` limiter), `400 ms` post-cue VAD blanking (`CUE_BLANKING_FRAMES = 20`) to ignore speaker echo, `300 ms` pre-roll, `3.0s` silence cooldown, `500 ms` pause / `12.0s` cap chunking, and `>= 100 ms` zero-padded tail flush on 2nd hotkey.

## Deferred / Pending Interactive Verification

- **Post-processing**: Optional local cleanup/formatting only if total post-processing latency stays within **2–3 seconds** (not implemented; deferred unless requested).
- **Live desktop verification**: Interactive typing check across Konsole, Firefox, and Electron/XWayland, plus visual verification of the rebuilt `murmur_glass.so` after `sudo cmake --install`.
