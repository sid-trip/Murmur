# Murmur — Workspace Routing (Layer 1)

Use this file to pick the active stage and load only the files that stage needs.

## Stage Pipeline

| Stage | Folder | Purpose | Status |
|---|---|---|---|
| 01 | `stages/01_architecture/` | Lock Wayland plumbing (refraction, hotkeys, injection), streaming/chunking strategy, and daemon-to-UI IPC | Done |
| 02 | `stages/02_backend_daemon/` | Build Rust daemon (PipeWire + gated AGC + HP VAD + `pv2` ONNX + bounded live streaming + Wayland hotkey/inject + IPC) | Done (`69fc948`; optional EIS diagnostics/spoken-punctuation open) |
| 03 | `stages/03_liquid_glass_ui/` | Build Qt6 QML Dynamic Island (`layer-shell-qt` + `murmur_glass.so`, warping clear glass, water-drop exit) | Done (`45a7fe8`, live-verified on `eDP-1`) |
| 04 | `stages/04_integration_qa/` | End-to-end latency, Wayland/XWayland app matrix, EIS resilience, optional `<2-3s` post-processing & packaging | Pending cross-app QA & install/release packaging |

## Layer 3 Shared Factory Files

- `_config/product-spec.md`: locked stack, UX #1 state machine, visual requirements, and open decisions.
- `_config/system-profile.md`: verified local hardware, toolchains, mic levels, and STT model benchmarks.
- `shared/ipc-contract.md`: locked newline-delimited JSON protocol over `$XDG_RUNTIME_DIR/murmur.sock`.
