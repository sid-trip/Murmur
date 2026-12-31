# Stage 01 — Architecture & Wayland Spikes (Layer 2)

## Inputs

- Layer 3 (reference): `../../_config/product-spec.md`
- Layer 3 (reference): `../../_config/system-profile.md`

## Process

1. Verify KDE Plasma `6.8.4` Wayland capabilities (available Qt6 / `layer-shell-qt` packages, KWin effect vs region capture feasibility for clear warping glass, GlobalShortcuts portal / `evdev`, `libei` / `uinput` / clipboard injection).
2. Propose and pick the smallest working architecture for:
   - Liquid-glass refraction + water-drop shader path
   - Global hotkey trigger and non-focus-stealing text injection
   - Chunked/streaming `pv2` (`ort`) execution + AGC + 3s silence cooldown + mid-speech cancel-flush
   - Local Unix-socket IPC schema between Rust daemon and Qt6 QML UI
3. Flag any missing system packages (`cmake`, `qt6-wayland`, `layer-shell-qt`, `pipewire` dev headers) before code starts.

## Outputs

- `architecture.md` -> `output/`
- `ipc-contract.md` -> `output/` (copied/promoted to `../../shared/` upon human approval)
