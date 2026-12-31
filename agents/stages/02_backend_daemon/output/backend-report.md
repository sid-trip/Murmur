# Stage 02 — Rust Backend Daemon Report

## 1. Deliverables & File Layout

All implementation files reside under `/home/sky/Documents/CODE/Murmur/daemon/` plus the bundled mel-preprocessor asset:

- [`assets/models/nemo128.onnx`](file:///home/sky/Documents/CODE/Murmur/assets/models/nemo128.onnx) (`136K`, copied from `onnx_asr`)
- [`daemon/Cargo.toml`](file:///home/sky/Documents/CODE/Murmur/daemon/Cargo.toml) — defines `murmurd` (`default-run`) and `murmur` binaries
- [`daemon/dev.murmur.Murmur.desktop`](file:///home/sky/Documents/CODE/Murmur/daemon/dev.murmur.Murmur.desktop) — XDG portal desktop identity template
- [`daemon/src/main.rs`](file:///home/sky/Documents/CODE/Murmur/daemon/src/main.rs) — `murmurd` runtime, `spawn_inference_worker`, state-machine event loop, and `--smoke <wav>` mode
- [`daemon/src/bin/murmur.rs`](file:///home/sky/Documents/CODE/Murmur/daemon/src/bin/murmur.rs) — lightweight `murmur <toggle|cancel|quit>` CLI client (`317K` release binary)
- [`daemon/src/stt.rs`](file:///home/sky/Documents/CODE/Murmur/daemon/src/stt.rs) — `ModelPaths::discover`, `ParakeetEngine` (`ort = "=2.0.0-rc.14"`), TDT greedy decoder, `format_sentencepiece`, `join_chunks`
- [`daemon/src/audio.rs`](file:///home/sky/Documents/CODE/Murmur/daemon/src/audio.rs) — `DownmixResampler`, `Agc`, `CaptureHandle` (`cpal` PipeWire + SPSC `ringbuf`), `play_sound_cue` (`pw-play`), `load_wav_mono_16k`
- [`daemon/src/vad.rs`](file:///home/sky/Documents/CODE/Murmur/daemon/src/vad.rs) — `VadStateMachine` (adaptive RMS/ZCR, `400 ms` `CUE_BLANKING_FRAMES = 20` post-cue speaker-echo blanking, `300 ms` pre-roll, `3.0 s` no-speech cooldown, `500 ms` pause / `12.0 s` cap chunking, `>= 100 ms` flush zero-padding)
- [`daemon/src/ipc.rs`](file:///home/sky/Documents/CODE/Murmur/daemon/src/ipc.rs) — `$XDG_RUNTIME_DIR/murmur.sock` newline-delimited JSON server, `ClientCommand`, `DaemonEvent`, `EventBus`
- [`daemon/src/portal.rs`](file:///home/sky/Documents/CODE/Murmur/daemon/src/portal.rs) — `init_app_identity` (`register_host_app`), `spawn_global_shortcuts` (`GlobalShortcuts` v2 calling `bind_shortcuts` unconditionally with `CTRL+ALT+space` so `xdg-desktop-portal-kde` activates saved `KGlobalAccel` bindings across reboots without dialog), `connect_remote_desktop_eis` (`PersistMode::ExplicitlyRevoked` + `$XDG_STATE_HOME/murmur/remote_desktop_token`)
- [`daemon/src/inject.rs`](file:///home/sky/Documents/CODE/Murmur/daemon/src/inject.rs) — `TextInjector` (`reis = "0.7.1"` `tokio` actor preferring `ei_text.utf8`, falling back to `ei_keyboard` XKB keycode synthesis via `KeyLookup`, and `wl-copy` if portal EIS is unavailable)

## 2. Build & Binary Verification

- **Toolchain**: `rustc 1.99.0 (b940084d7 2026-09-28)`, `cargo 1.99.0 (5f94df478 2026-08-27)`, `ort = "=2.0.0-rc.14"` (statically linked against cached `libonnxruntime.a`), `cpal = "0.18.2"` (`pipewire`), `ashpd = "0.14.3"` (`tokio`, `global_shortcuts`, `remote_desktop`, `screencast`), `reis = "0.7.1"` (`tokio`).
- **Missing system packages**: None. (`libpipewire-0.3 1.6.12`, `libspa-0.2 0.2`, `libei-1.0 1.6.0`, `pw-play`, `wl-copy` all present.)
- **Release build** (`cargo build --release` in `daemon/`): **0 errors, 0 warnings**.
  - `target/release/murmurd`: `29M`
  - `target/release/murmur`: `317K`

## 3. Unit Tests (`cargo test`)

Executed after final edits (`14 passed; 0 failed; 0 ignored`):

- `ipc::tests::deserialize_commands` — ok
- `ipc::tests::serialize_contract_events` — ok
- `audio::tests::resampler_48k_stereo_to_16k_mono` — ok
- `audio::tests::resampler_44k1_mono_length` — ok
- `audio::tests::agc_boosts_quiet_and_limits_loud` — ok
- `vad::tests::cue_blanking_ignores_early_echo_and_preserves_3s_cooldown` — ok
- `vad::tests::cooldown_after_3_seconds_silence` — ok
- `vad::tests::speech_onset_prepends_preroll_and_commits_on_pause` — ok
- `vad::tests::max_12s_cap_forces_commit` — ok
- `vad::tests::stop_and_flush_pads_short_tail_and_handles_listening` — ok
- `stt::tests::vocab_parsing` — ok
- `stt::tests::tdt_logit_selection` — ok
- `stt::tests::sentencepiece_formatting` — ok
- `stt::tests::chunk_joining` — ok

## 4. `pv2` ONNX Smoke Test (`/tmp/murmur_test.wav`)

Command executed on release binary:
```
./target/release/murmurd --smoke /tmp/murmur_test.wav
```

Observed output:
```
wav: /tmp/murmur_test.wav
audio_duration_s: 12.585
model_load_s: 1.263
inference_s: 0.506
vm_rss_mb: 1056
transcript: So for this new UI I want it to be jawdropping, I want it to be glamorous, metaphorical and I don't know what else, but I wanted to make it insanely good, okay?
```

## 5. Key Implementation & Portal Notes

- **`ort` Threading**: `encoder-model.int8.onnx` and `decoder_joint-model.int8.onnx` use `with_intra_threads(6)` and `with_inter_threads(1)`; `nemo128.onnx` uses `(1, 1)`.
- **`ashpd` `screencast` feature**: `ashpd 0.14.3` requires enabling the `screencast` feature alongside `remote_desktop` due to an unconditional `super::screencast::Stream` import in `remote_desktop.rs`.
- **Non-`Send` `reis` stream**: `EiConvertEventStream` is `!Send`, so `TextInjector` runs `EisSession` on a dedicated `tokio::runtime::Builder::new_current_thread()` + `LocalSet` thread (`murmur-inject`), pre-compiling XKB keymaps into a `KeyLookup` `HashMap`.
- **End-to-end desktop portal interactive flow**: Interactive GUI portal approval for `GlobalShortcuts` / `RemoteDesktop` (`PersistMode::ExplicitlyRevoked`) was not triggered headlessly during this automated build; socket fallback (`murmur toggle`) and `wl-copy` clipboard fallback are wired so `murmurd` never crashes if portals are ungranted.
