# Murmur — Agent Workspace (Layer 0)

You are working on **Murmur**, a local-first, ultra-fast voice-to-text dictation app for Linux (KDE Plasma on Wayland) with a liquid-glass Dynamic Island HUD.

## Workspace Layout (ICM)

All agent context lives under `agents/` using the 5-layer Interpretable Context Methodology:

- `agents/AGENTS.md` (Layer 0): workspace identity and operating rules (this file).
- `agents/CONTEXT.md` (Layer 1): stage routing and shared resource map.
- `agents/_config/` (Layer 3): stable hardware profile, benchmark baseline, and product constraints.
- `agents/shared/` (Layer 3): cross-stage contracts (IPC schema, shared conventions) once locked.
- `agents/stages/<NN_stage>/CONTEXT.md` (Layer 2): stage contract (`Inputs`, `Process`, `Outputs`).
- `agents/stages/<NN_stage>/references/` (Layer 3): stage-specific docs and spikes.
- `agents/stages/<NN_stage>/output/` (Layer 4): per-stage deliverables for human review before the next stage runs.

## Rules

1. **One stage, one job**: Read `agents/CONTEXT.md`, then load only the active stage's `CONTEXT.md` and the exact Layer 3/4 files listed in its `## Inputs`.
2. **Plain text handoffs**: Stages communicate through markdown/JSON files in `output/`. Do not advance past a stage until its output is reviewed.
3. **Verify on target**: Hardware/compositor assumptions (`KDE Plasma Wayland`, `i5-1335U`, `pv2` ONNX) must be checked against `agents/_config/system-profile.md` or measured directly.
4. **Keep it lean**: No speculative abstractions, unused config knobs, or framework bloat.
5. **Commit as we go**: Commit logical changes cleanly on `master` as stages or fixes complete, keeping build artifacts excluded via `.gitignore`.
