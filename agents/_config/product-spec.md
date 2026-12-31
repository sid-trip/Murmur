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
  6. **Audio cues (sub-1s, locked)**: `start_01_warm_pop.wav` (`0.240s`, `48000Hz`) on start; `end_02_warm_fade.wav` (`0.720s`, `48000Hz`) on end.

## Open Decisions (Not Locked Yet)

- **Global hotkey + text injection on KDE Wayland**: Decide in Stage 02 spike among XDG GlobalShortcuts / `murmur toggle`, and `libei` (`ei_keyboard` vs `ei_text`).
- **Streaming vs VAD-chunked `pv2`**: How partial words are buffered so stopping mid-utterance preserves already-spoken text with minimal latency.
- **Post-processing**: Optional cleanup/formatting only if total post-processing latency stays within **2–3 seconds** (or faster).
- **UI stacking details**: `layer-shell-qt` + `murmur_glass.so` build and shader tuning.
