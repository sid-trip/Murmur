# Stage 04 — Integration & QA Report

## 1. Deliverables & Environment Setup

- **Local XDG Desktop Entry**: Installed [`dev.murmur.Murmur.desktop`](file:///home/sky/.local/share/applications/dev.murmur.Murmur.desktop) (copied from [`daemon/dev.murmur.Murmur.desktop`](file:///home/sky/Documents/CODE/Murmur/daemon/dev.murmur.Murmur.desktop)) with `Exec=/home/sky/Documents/CODE/Murmur/daemon/target/release/murmurd` so KDE XDG desktop portals resolve `dev.murmur.Murmur` to the release binary.
  - Refreshed KDE service cache with `kbuildsycoca6 --noincremental` (exit `0`).
- **Unified Launcher**: Created [`run.sh`](file:///home/sky/Documents/CODE/Murmur/run.sh) (`17` lines, `chmod +x`), starting `murmurd` and `murmur-ui` concurrently and trapping `SIGINT`, `SIGTERM`, and `EXIT` to terminate and reap both processes cleanly.
- **UI Source Status**: Neither `ui/murmur-ui/` nor `ui/murmur_glass/` was modified; `murmur-ui` connected to `$XDG_RUNTIME_DIR/murmur.sock` and ran with zero stdout/stderr errors during live `WAYLAND_DISPLAY=wayland-1` QA.

---

## 2. Live Integration QA Results (`murmurd` + `murmur-ui`)

All automated checks ran against the compiled release binaries (`/home/sky/Documents/CODE/Murmur/daemon/target/release/murmurd`, `/home/sky/Documents/CODE/Murmur/daemon/target/release/murmur`, `/home/sky/Documents/CODE/Murmur/ui/murmur-ui/murmur-ui`) on live `WAYLAND_DISPLAY=wayland-1` (`XDG_RUNTIME_DIR=/run/user/1000`), with a Python `AF_UNIX` observer attached alongside `murmur-ui`.

### 2.1 Startup & Portal / IPC Readiness
- **Daemon startup**: `murmurd` loaded `pv2` (`nemo-parakeet-tdt-0.6b-v2` int8 ONNX) in `0.83s`–`1.28s` (`RSS: 926 MB`–`942 MB`) and bound `/run/user/1000/murmur.sock` (`SOCKET_READY_S=1.306s`).
- **Daemon log**:
  ```text
  [stt] pv2 loaded in 0.87s (RSS: 926 MB)
  [ipc] listening on /run/user/1000/murmur.sock
  [inject] EIS connected (ready=true)
  ```
- **UI log**: Empty (`0` QML/shader/socket warnings or errors).

### 2.2 3-Second No-Speech Cooldown (Real Default Speaker Output)
Verified **without** any PipeWire null sink, using the live laptop speaker (`alsa_output.pci-0000_00_1f.3-platform-skl_hda_dsp_generic.HiFi__Speaker__sink`) and internal mic (`alsa_input.pci-0000_00_1f.3-platform-skl_hda_dsp_generic.HiFi__Mic1__source`) after adding the `400 ms` (`CUE_BLANKING_FRAMES = 20`) post-cue VAD blanking window in [`VadStateMachine`](file:///home/sky/Documents/CODE/Murmur/daemon/src/vad.rs#L36-L197):
- `murmur toggle` -> `{"event":"state","state":"listening","reason":"hotkey"}` at **`0.0047s`** (`4.7 ms`).
- `level` events streamed at **~50 Hz** (`150` events over ~3.0s). Acoustic echo from `start_01_warm_pop.wav` reached normalized `rms = 0.079130` within the first `500 ms`, while `vad` remained `false` across all `150` events (`ANY_VAD_TRUE=False`) and did not transition to `speaking`.
- Auto-dismiss fired at **`3.0873s`** from `toggle` (**`3.0826s`** after `listening`):
  - `{"event":"dismiss","animation":"fade","chars":0}`
  - `{"event":"state","state":"idle","reason":"cooldown"}`
- `murmur quit` exited `murmurd` with exit code `0` in **`0.0645s`** and removed `/run/user/1000/murmur.sock` (`SOCK_EXISTS=False`), with `murmur-ui` producing zero stderr output.

### 2.3 Double `murmur toggle` (Silent & Active PipeWire Audio)
- **Silent audio (second `toggle` while `listening`)**:
  - `toggle #1` -> `state: listening` (`0.0046s`), `23` `level` events over `~0.46s`.
  - `toggle #2` -> cleanly aborted/flushed in **`0.0021s`** (`2.1 ms`) with `{"event":"dismiss","animation":"fade","chars":0}` and `{"event":"state","state":"idle","reason":"done"}` (no crash).
- **Active audio (second `toggle` while `speaking`)**:
  - `toggle #1` -> `state: listening` (`0.0124s`) -> `state: speaking` (`0.3217s`, `205` `level` events).
  - `toggle #2` -> `state: finalizing` (`0.0089s`) -> `{"event":"dismiss","animation":"drop","chars":39}` + `{"event":"state","state":"idle","reason":"done"}` (`0.0813s`).

### 2.4 `murmur quit` & `run.sh` Signal Cleanup
- **`murmur quit`**: Exited `murmurd` with exit code `0` in **`0.0325s`**–`0.0651s` and removed `/run/user/1000/murmur.sock` (`SOCK_EXISTS=False`).
- **`./run.sh` + `SIGINT`**: Started both `murmurd` and `murmur-ui`; sending `SIGINT` terminated both processes in **`0.0398s`** (`exit 130`), removed `/run/user/1000/murmur.sock` (`SOCK_EXISTS=False`), and left zero stray processes.

### 2.5 Speaker Cue Echo Mitigation (`400 ms` Post-Cue Blanking)
Previously, playing `start_01_warm_pop.wav` (`0.240s`) through the built-in laptop speakers (`Raptor Lake-P/U/H cAVS Speaker`) leaked into `HiFi__Mic1__source` around `0.24s`–`0.31s` (`rms` spiking to `0.079`–`0.095`), triggering a false `speaking` transition. [`VadStateMachine::push_frame`](file:///home/sky/Documents/CODE/Murmur/daemon/src/vad.rs#L85-L161) now applies `CUE_BLANKING_FRAMES = 20` (`400 ms` at `20 ms`/frame) at the start of `ListenPhase::Listening`:
- Keeps `vad: false` and ignores onset detection, `preroll`, `active_segment`, and `noise_rms` updates during the first `400 ms` so start-cue speaker echo cannot trigger `Speaking` or pollute the speech buffer.
- Still increments `listening_frames` toward `COOLDOWN_FRAMES = 150` (`3.0s`), preserving the exact `3.0s` auto-dismiss window (verified by unit test `vad::tests::cue_blanking_ignores_early_echo_and_preserves_3s_cooldown` — all `14` `murmurd` unit tests pass — and by the live real-speaker QA pass in §2.2).

### 2.6 Post-QA Fixes Applied (`portal.rs`, `murmur_glass.cpp`, `Main.qml`, `pill.frag`)
- **`Ctrl+Alt+Space` reboot activation (`daemon/src/portal.rs`)**: Removed the `list_shortcuts` skip in `run_global_shortcuts` so `bind_shortcuts` always runs on startup (`xdg-desktop-portal-kde`'s `loadActions()` does not call `KGlobalAccel::self()->setShortcut`, which left `/component/dev_murmur_Murmur` `isActive = false` after reboot). Verified `14 passed; 0 failed` (`cargo test`) and clean release build.
- **KWin glass & QML animation fixes**: Fixed `murmur_glass.cpp` interior alpha hollowing, Y-axis normal/refraction sign flip, wave-alpha normal boiling, static ellipse cutoff, and double `WindowPaintData`, plus `Main.qml` / `pill.frag` smooth re-trigger, RMS envelope smoothing, and `uDrop` drain (see `stages/03_liquid_glass_ui/output/ui-report.md` §3).

---

## 3. Post-Processing Status

- Optional local LLM/text post-processing (`< 2–3s` latency budget) is **not implemented** and remains deferred unless explicitly requested; `pv2` already produces punctuated, cased English output directly (`0.40s`–`0.61s` inference on 9–12s clips).

---

## 4. Interactive Desktop Checklist (Requires Human Verification)

1. **KDE XDG Portal Consent & Hotkey (`Ctrl+Alt+Space`)**:
   - Launch `./run.sh` from a desktop terminal and approve any first-run KDE `GlobalShortcuts` / `RemoteDesktop` portal dialog (`PersistMode::ExplicitlyRevoked` saves the RemoteDesktop restore token under `$XDG_STATE_HOME/murmur/remote_desktop_token`).
2. **KWin Liquid-Glass Refraction Plugin (`murmur_glass.so`)**:
   - [`ui/murmur_glass/build/bin/kwin/effects/plugins/murmur_glass.so`](file:///home/sky/Documents/CODE/Murmur/ui/murmur_glass/build/bin/kwin/effects/plugins/murmur_glass.so) is compiled (`59K`). Install/reinstall and reload the KWin effect:
     ```bash
     sudo cmake --install /home/sky/Documents/CODE/Murmur/ui/murmur_glass/build
     qdbus6 org.kde.KWin /Effects org.kde.kwin.Effects.unloadEffect murmur_glass
     qdbus6 org.kde.KWin /Effects org.kde.kwin.Effects.loadEffect murmur_glass
     ```
   - Visually verify background refraction behind the top-center pill + water-drop exit animation.
3. **Live-Mic End-to-End Typing Matrix**:
   - With `./run.sh` running, test `Ctrl+Alt+Space` start -> speech -> second-press mid-sentence flush -> complete utterance drop-dismiss across:
     - **Konsole** (native Wayland terminal)
     - **Firefox** (native Wayland browser URL bar & text area)
     - **Electron / Chromium** (e.g., VS Code / Discord / Brave, Wayland or XWayland)
   - Confirm no focus loss when the `murmur-ui` LayerShell overlay appears/dismisses.
