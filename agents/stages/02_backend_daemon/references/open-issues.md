# Stage 02 — Rust Backend Daemon: Open Issues & Streaming Plan

## 1. Fixed in Code (`daemon/src/inject.rs`)

- Swapped `(seq, serial)` arguments in [`EisSession::type_text`](file:///home/sky/Documents/CODE/Murmur/daemon/src/inject.rs#L192-L231) (`dev.device.device().start_emulating(serial, seq)` on both `ei::Text` and `ei::Keyboard`). Verified 2 consecutive `murmur toggle` IPC sessions stream audio (`32` and `33` level frames) and `cargo test` passes (`14 passed; 0 failed`).

## 2. Intermittent Hotkey / Dictation Drops ("Sometimes works, sometimes stops suddenly")

- **Symptom**: Repeated `Ctrl+Alt+Space` works across multiple turns, then suddenly produces no output on a session, then works again on the next attempt without restarting `murmurd`.
- **Suspects to inspect & instrument**:
  1. **Adaptive VAD threshold drift (`daemon/src/vad.rs:136, 191-194`)**: `self.noise_rms` adapts up to `0.04`, pushing `thresh = (noise_rms * 2.5).max(0.025)` up to `0.10`. A noise spike during `Listening` can cause normal speech to be classified as silence (`FlushResult::NoSpeech` or `CooldownExpired`).
  2. **Silent pipeline drops (`daemon/src/main.rs:171-275`, `daemon/src/inject.rs:261-291`)**: `murmurd` currently logs errors, not per-session transitions (`Toggle` received, `vad.stop_and_flush()` reason, `Finalize` char count, `inject` method used, or `DevicePaused` / `Disconnected` events).
  3. **EIS session state between sessions (`daemon/src/inject.rs:135-182, 278-290`)**: Check whether `libeis` sends `DevicePaused` / `Disconnected` or drops focus on `ei_text.utf8`, and ensure `handle_inject` falls back to `wl-copy` or reconnects reliably whenever `EisSession` fails.
- **Next step**: Add concise one-line stderr diagnostics per session (`[toggle]`, `[vad]`, `[stt]`, `[inject]`) and capture a live intermittent failure in `./run.sh`.

## 3. Longer Dictation & Live Streaming Injection

- **Symptom / Request**: Longer dictations feel unsupported/risky because nothing types until the second `Ctrl+Alt+Space` (and if anything drops at the end, the entire utterance is lost). User asked: *"can we start streaming?"*
- **Current behavior (`daemon/src/main.rs:35-95, 228-272`, `daemon/src/vad.rs:6-8, 153-161`)**:
  - `VadStateMachine` already emits `VadAction::CommitChunk(samples)` on `>= 500 ms` pauses (`PAUSE_COMMIT_FRAMES = 25`, `MIN_CHUNK_SAMPLES = 12_800`) or `12.0 s` max cap (`MAX_CHUNK_SAMPLES = 192_000`).
  - `spawn_inference_worker` transcribes each `InferRequest::Chunk` immediately, **but buffers all strings in `chunks: Vec<String>`** and waits for `InferRequest::Finalize` before returning the joined text for a single `injector.inject(text)` call.
- **Streaming plan (smallest complete change using `pv2`)**:
  - Note: `pv2` (`nemo-parakeet-tdt-0.6b-v2`) is an offline TDT model (not a causal token-streaming RNN-T), so streaming in Murmur is **live incremental chunk injection**:
    1. As soon as `murmur-infer` finishes a `CommitChunk`, send the chunk text back to the main loop (or `TextInjector`) and inject it immediately while recording continues (handling inter-chunk spacing cleanly via `has_injected_in_session` + `join_chunks`-compatible space rules, avoiding duplicate spaces/leading spaces).
    2. On `Finalize` (2nd `Ctrl+Alt+Space`), transcribe and inject only the remaining `tail` segment (preserving `session_id` cancellation/discard safety so canceled/aborted chunks never leak).
    3. Verify long-utterance behavior (`> 12s` continuous speech, multi-chunk `> 512` byte UTF-8 in `ei_text.utf8`, and focus stability across chunks).
