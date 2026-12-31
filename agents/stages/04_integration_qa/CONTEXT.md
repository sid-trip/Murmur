# Stage 04 — Integration, QA & Post-Processing (Layer 2)

## Inputs

- Layer 4 (working): `../02_backend_daemon/output/backend-report.md`
- Layer 4 (working): `../03_liquid_glass_ui/output/ui-report.md`
- Layer 3 (reference): `../../_config/product-spec.md`
- Layer 3 (reference): `../../_config/system-profile.md`

## Process

1. Wire daemon + QML overlay end-to-end and measure real hotkey-to-text-injected latency.
2. Test text injection across native Wayland apps, XWayland apps, terminals, and browsers without focus loss.
3. Verify UX #1 edge cases: 3s no-speech auto-dismiss, mid-sentence second-hotkey partial flush, quiet mic AGC, rapid re-triggering.
4. If requested, evaluate and integrate optional local post-processing strictly within the 2–3s latency budget.

## Outputs

- `qa-report.md` -> `output/` (end-to-end timings, app compatibility matrix, known limits)
