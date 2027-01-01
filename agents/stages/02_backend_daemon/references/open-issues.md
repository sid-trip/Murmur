# Stage 02 — Rust Backend Daemon: Open Issues & Streaming Plan

## 1. Fixed in Code (`c47af73` .. `69fc948`)

1. **Second-hotkey EIS ordering (`c47af73`)**: Swapped `(seq, serial)` arguments to `start_emulating(serial, seq)` in [`daemon/src/inject.rs`](file:///home/sky/Documents/CODE/Murmur/daemon/src/inject.rs) on both `ei::Text` and `ei::Keyboard`.
2. **Pre-AGC High-Pass VAD & Noise-Floor Drift (`3072378` .. `69fc948`)**:
   - Added `~270 Hz` pre-AGC high-pass RMS filtering (`VadHighPass` in [`daemon/src/audio.rs`](file:///home/sky/Documents/CODE/Murmur/daemon/src/audio.rs)) and gated `Agc::process_frame_gated` boost so room silence (`0.024..0.035` RMS) is never amplified to `-18 dBFS`.
   - Raised `ONSET_DEBOUNCE_FRAMES = 4` (`80 ms`) and threshold multiplier to `(noise_rms * 2.25).max(0.015)`, added `MAX_TRAILING_SILENCE_FRAMES = 8` (`160 ms`) trimming, and gated post-pause commits/`stop_and_flush` on `speech_frames >= ONSET_DEBOUNCE_FRAMES` in [`daemon/src/vad.rs`](file:///home/sky/Documents/CODE/Murmur/daemon/src/vad.rs). Verified live with zero phantom `"Yeah."`/`"Mm."` filler hallucinations.
3. **Live Incremental `BackSpace` Streaming (`3072378` .. `69fc948`)**:
   - Replaced buffer-until-end behavior with periodic `Preview` inference (`MIN_PREVIEW_SAMPLES = 16_000`, `PREVIEW_HOP_SAMPLES = 5_600`, active speech gate `vad.silence_frames() <= 4`) + bounded 2-word-tail [`StreamDiff`](file:///home/sky/Documents/CODE/Murmur/daemon/src/stt.rs) + atomic single-channel `ei::Keyboard` `BackSpace` + `type_with_xkb` / `254`-byte `ei_text.utf8` chunking in [`daemon/src/inject.rs`](file:///home/sky/Documents/CODE/Murmur/daemon/src/inject.rs).

## 2. Remaining Open Items

1. **Cross-App `BackSpace` & EIS Resilience Matrix**:
   - Verify live `StreamEdit` (`BackSpace` counts + `254`-byte `ei_text.utf8` / XKB fallback) and `>12s` multi-chunk dictations across Konsole, Firefox, and Electron/XWayland.
   - Audit EIS `DevicePaused` / `Disconnected` handling in [`daemon/src/inject.rs`](file:///home/sky/Documents/CODE/Murmur/daemon/src/inject.rs) to ensure clean recovery or `wl-copy` fallback across all failure modes.
2. **Optional Spoken Punctuation & `$PATH` Install**:
   - Optional voice-spoken punctuation mapping (e.g. `"exclamation mark"` -> `!`) and installing `murmur`/`murmurd` into `$PATH` (`install.sh` / systemd user service).
