# Stage 02 — Rust Backend Daemon (Layer 2)

## Inputs

- Layer 4 (working): `../01_architecture/output/architecture.md`
- Layer 3 (reference): `../../shared/ipc-contract.md`
- Layer 3 (reference): `../../_config/product-spec.md`
- Layer 3 (reference): `../../_config/system-profile.md`

## Process

1. Implement the persistent Rust daemon with `pv2` (`nemo-parakeet-tdt-0.6b-v2` `int8`, `intra_op_num_threads=6`) pinned in RAM.
2. Implement PipeWire audio capture, software AGC / soft peak normalization, and VAD with the 3-second no-speech cooldown.
3. Implement state machine: immediate listen on hotkey, incremental/chunked transcription, and second-hotkey stop-and-flush of already-transcribed text.
4. Implement chosen Wayland hotkey listener, text injector, and Unix-socket IPC server emitting state + live audio level events for the HUD.
5. Verify cold load, inference latency, and partial-flush behavior with unit/integration tests.

## Outputs

- `backend-report.md` -> `output/` (build status, binary RAM/latency measurements, verified edge cases)
