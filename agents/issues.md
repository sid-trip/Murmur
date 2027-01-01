# Murmur — Open Issues & Stage Backlog

Read `agents/AGENTS.md` and `agents/CONTEXT.md` first.

## Current Repo State

- **Git branch**: `master` (uncommitted fixes in `daemon/src/inject.rs`, `ui/murmur_glass/murmur_glass.cpp`, `ui/murmur_glass/murmur_glass.h`).
- **Environment**: Linux `x86_64`, KDE Plasma `6.8.4` (`kwin_wayland`, OpenGL ES 3.2 on Intel Iris Xe, `eDP-1` `1920x1080@60Hz` `Scale: 1`), `i5-1335U`, `15Gi` RAM, `rustc 1.99.0`, `Qt 6.12.1`, `cmake 4.5.2`.
- **Installed KWin plugin**: `/usr/lib/qt6/plugins/kwin/effects/plugins/murmur_glass.so` (updated build `16:16:39`, `69520` B).
- **Important safety rule**: **Never** run `kwin_wayland --virtual` on the live `DBUS_SESSION_BUS_ADDRESS`. Always wrap virtual compositor tests in `dbus-run-session`.

---

## Organised Backlog by Stage

### Stage 03 (`agents/stages/03_liquid_glass_ui/references/open-issues.md`) — UI Position & Ghost Trails
1. **Pending Plasma session restart**: `murmur_glass.cpp` / `murmur_glass.h` fixes are built, verified in isolated `kwin_wayland --virtual` (top-center placement, upright refraction, clean mid-drop & zero post-dismiss trails), and installed to `/usr/lib/qt6/plugins/kwin/effects/plugins/murmur_glass.so`. However, `qdbus6 org.kde.KWin /Effects unloadEffect/loadEffect` does **not** `dlclose()` plugins in `kwin_wayland`, so the live desktop is still running the old in-memory `.so` until logout/login (or Plasma Wayland restart).
2. **Post-restart live verification**: Confirm zero trails on `eDP-1` (`EglGbmBackend`) across repeated `Ctrl+Alt+Space` cycles without needing `Meta+Shift+S`.

### Stage 02 (`agents/stages/02_backend_daemon/references/open-issues.md`) — Reliability, Long Typing & Streaming
1. **Fixed**: Swapped `start_emulating(seq, serial)` -> `start_emulating(serial, seq)` in `daemon/src/inject.rs`.
2. **Open — Intermittent hotkey/output drops**: Repeated `Ctrl+Alt+Space` works most of the time, then occasionally drops an utterance and recovers on the next press without restarting `murmurd`. Inspect `vad.rs` (`noise_rms` threshold drift up to `0.10`), `inject.rs` (EIS pause/disconnect), `portal.rs` (`GlobalShortcuts`), and add concise per-session stderr logging in `main.rs`.
3. **Open — Long typing & live streaming**: `CommitChunk` (`500 ms` pause / `12.0 s` cap) currently buffers all transcribed chunks in `murmur-infer` until `Finalize`. Switch to live incremental chunk injection while recording (inject each finished chunk immediately, then only `tail` on `Finalize`) and test multi-chunk / `>12s` / `>512`-byte utterances.

---

## Quick Verification Commands

- Rebuild & test daemon:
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
