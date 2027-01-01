# Murmur — Open Issues & Stage Backlog

Read `agents/AGENTS.md` and `agents/CONTEXT.md` first.

## Current Repo State

- **Git branch**: `master` at commit `69fc948` (clean working tree).
- **Environment**: Linux `x86_64`, KDE Plasma `6.8.4` (`kwin_wayland`, OpenGL ES 3.2 on Intel Iris Xe, `eDP-1` `1920x1080@60Hz` `Scale: 1`), `i5-1335U`, `15Gi` RAM, `rustc 1.99.0`, `Qt 6.12.1`, `cmake 4.5.2`.
- **Installed KWin plugin**: `/usr/lib/qt6/plugins/kwin/effects/plugins/murmur_glass.so` (`69520` B).
- **Important safety rule**: **Never** run `kwin_wayland --virtual` on the live `DBUS_SESSION_BUS_ADDRESS`. Always wrap virtual compositor tests in `dbus-run-session`.

---

## Organised Backlog by Stage

### Completed Since Initial Build (`45a7fe8` .. `69fc948`)

1. **Stage 03 (`45a7fe8`) — KWin glass position & ghost trails**: Fixed `dest` device coords + `prePaintScreen` damage expansion + `GL_SCISSOR_TEST` hardware clip in [`murmur_glass.cpp`](file:///home/sky/Documents/CODE/Murmur/ui/murmur_glass/murmur_glass.cpp); verified live on `eDP-1` after Plasma session restart (top-center pill, zero trails). *(Note: `qdbus6 ... unloadEffect/loadEffect` does not `dlclose()` plugins; `.so` updates on disk require restarting `kwin_wayland`.)*
2. **Stage 02 (`c47af73`) — Second-hotkey EIS fix**: Swapped `start_emulating(seq, serial)` -> `start_emulating(serial, seq)` in [`daemon/src/inject.rs`](file:///home/sky/Documents/CODE/Murmur/daemon/src/inject.rs).
3. **Stage 02 (`3072378` .. `69fc948`) — Live `BackSpace` streaming & anti-hallucination VAD/AGC**: Added pre-AGC `~270 Hz` high-pass VAD ([`VadHighPass`](file:///home/sky/Documents/CODE/Murmur/daemon/src/audio.rs)), gated AGC ([`Agc::process_frame_gated`](file:///home/sky/Documents/CODE/Murmur/daemon/src/audio.rs)), bounded 2-word-tail [`StreamDiff`](file:///home/sky/Documents/CODE/Murmur/daemon/src/stt.rs) + single-channel `ei::Keyboard` `BackSpace` + `254`-byte `ei_text.utf8` chunking ([`daemon/src/inject.rs`](file:///home/sky/Documents/CODE/Murmur/daemon/src/inject.rs)), `MAX_TRAILING_SILENCE_FRAMES = 8` trimming, and post-pause `speech_frames >= ONSET_DEBOUNCE_FRAMES` gating ([`daemon/src/vad.rs`](file:///home/sky/Documents/CODE/Murmur/daemon/src/vad.rs)). Verified live (zero phantom `"Yeah."`/`"Mm."`, clean in-place edits).

### Open Backlog

1. **Stage 04 — Cross-app Wayland / XWayland QA & EIS resilience**:
   - Verify live `BackSpace` + `ei_text.utf8` injection and `>12s` multi-chunk sessions across **Konsole**, **Firefox**, and **Electron/XWayland**.
   - Audit intermittent EIS pause/disconnect recovery & fallback behavior ([`open-issues.md`](file:///home/sky/Documents/CODE/Murmur/agents/stages/02_backend_daemon/references/open-issues.md)).
2. **Install Ergonomics & GitHub Releases Packaging**:
   - Install/link `murmur`, `murmurd`, `murmur-ui`, and `murmur_glass.so` onto `$PATH` / user systemd service (`murmur` CLI is currently only under `daemon/target/release/`).
   - Add `install.sh`, `README.md`, and `.github/workflows/release.yml` for GitHub Release artifacts (tarball / Arch `.pkg.tar.zst`).
3. **Optional Post-Processing / Spoken Punctuation**:
   - Voice-spoken punctuation commands (e.g. `"exclamation mark"` -> `!`) or `<2-3s` local LLM cleanup if requested.

---

## Quick Verification Commands

- Rebuild & test daemon (`18` unit tests):
  ```bash
  cargo test --manifest-path /home/sky/Documents/CODE/Murmur/daemon/Cargo.toml
  cargo build --release --manifest-path /home/sky/Documents/CODE/Murmur/daemon/Cargo.toml
  ```
- Rebuild & install KWin effect (requires Plasma Wayland session restart/logout-login to reload `.so` from disk):
  ```bash
  cmake --build /home/sky/Documents/CODE/Murmur/ui/murmur_glass/build -j$(nproc)
  sudo cmake --install /home/sky/Documents/CODE/Murmur/ui/murmur_glass/build
  ```
- Run live app with stderr visible:
  ```bash
  /home/sky/Documents/CODE/Murmur/run.sh
  ```
