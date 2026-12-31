# Stage 03 — Qt6 QML Liquid-Glass UI (Layer 2)

## Inputs

- Layer 4 (working): `../01_architecture/output/architecture.md`
- Layer 3 (reference): `../../shared/ipc-contract.md`
- Layer 3 (reference): `../../_config/product-spec.md`

## Process

1. Build the non-focus-stealing Wayland Dynamic Island overlay using the `layer-shell-qt` / KWin architecture chosen in Stage 01.
2. Implement the clear warping glass pill shader (refraction + background color warp, not frosted blur) and smooth audio-reactive visual feedback driven by IPC mic-level events.
3. Implement crisp state transitions: show on hotkey, 3s idle fade/dismiss, and the water-drop exit animation when transcription finishes.
4. Verify overlay stays non-focusable across KDE Wayland windows and renders smoothly without tearing or visual glitches.

## Outputs

- `ui-report.md` -> `output/` (rendering behavior, focus-safety verification, shader/animation notes)
