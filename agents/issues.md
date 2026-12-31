# Murmur — Open Issues & Handoff Context

Handoff doc for continuing in a fresh chat. Read `agents/AGENTS.md` and `agents/CONTEXT.md` first.

## Current Repo State

- **Git branch**: `master` (clean working tree before this file; commit logical fixes as you go).
- **Environment**: Linux `x86_64`, KDE Plasma `6.8.4` (`kwin_wayland`, OpenGL ES 3.2 on Intel Iris Xe), `i5-1335U`, `15Gi` RAM, `rustc 1.99.0`, `Qt 6.12.1`, `cmake 4.5.2`.
- **Installed KWin plugin**: `/usr/lib/qt6/plugins/kwin/effects/plugins/murmur_glass.so` (built from `ui/murmur_glass/`).
- **Important safety rule**: **Never** run `kwin_wayland --virtual` on the live `DBUS_SESSION_BUS_ADDRESS` (earlier un-isolated virtual KWin runs correlated with `Alt+Tab` breaking until logout/reboot). Always wrap any virtual compositor test in `dbus-run-session`. Logging out/back in restored `Alt+Tab`, and running `./run.sh` alone does **not** break `Alt+Tab`.

---

## Open Issues to Fix

### 1. Severe Animation Ghost Trail & Permanent Glare (`ui/murmur_glass/murmur_glass.cpp`, `ui/murmur-ui/`)
- **Symptom (user screenshot)**: Every animation frame of the pill and falling water drop leaves stamped ghost trails and lingering glare behind on screen after the pill shrinks/moves/exits.
- **Where to look**:
  - `ui/murmur_glass/murmur_glass.cpp:234-317` (`prePaintWindow`, `drawWindow`):
    - `prePaintWindow` only calls `data.setTranslucent()` and does not expand damage / repaint regions across the `320x120` window + `±16px` refraction neighborhood, nor force background repaint when the pill/droplet shrinks or hides.
    - `drawWindow` calls `vbo->render(deviceRegion, GL_TRIANGLES, false)` and blits `m_bgFbo->blitFromRenderTarget(renderTarget, viewport, logicalRect, texRect)` (`line 260`), then blends `fragColor` (`edgeCoverage = 1.0` inside the pill) back over `renderTarget`. If `renderTarget` was not repainted cleanly beneath the whole pill bounding box, `m_bgFbo` samples the previous frame's refracted rim/glare and stamps a persistent trail frame after frame.
  - Also check KWin's own `BlurEffect` / `ContrastEffect` pattern in `/usr/include/kwin/` (`prePaintScreen` / `prePaintWindow` / `paintScreen` / `effects->addRepaint(...)`) so background pixels behind the pill are clean every frame and zero trails remain when `murmur-ui` animates or hides.

### 2. Wrong Background Pixel Sampling ("takes the upper pixels and it's actually down") + Unexpected Vertical Position
- **Symptom**: The glass pill appears near the bottom of the screen (in the screenshot it sits over the bottom chat footer `"Gemini is AI and can make mistakes."`), yet the refracted texture inside the pill appears to pull pixels from above (`"takes the upper pixels and it's actually down"`).
- **Where to look**:
  - `ui/murmur_glass/murmur_glass.cpp:57-59, 104-112, 260, 283, 293-301`:
    - Compare `m_bgFbo->blitFromRenderTarget(renderTarget, viewport, logicalRect, texRect)` vs `effects->drawWindow(fgTarget, fgViewport, ...)` Y-orientation and `m_bgTex->matrix(NormalizedCoordinates)` (`uBgMatrix`) vs `m_fgTex->matrix(NormalizedCoordinates)` (`uFgMatrix`). `blitFromRenderTarget` likely produces a different texture Y-orientation or viewport-relative offset than `fgTarget`, causing `bgUv(vUv)` to sample vertically inverted or shifted coordinates relative to `dest`.
    - Also inspect `ui/murmur-ui/qml/Main.qml:13-20` (`LayerShellQt.Window.anchors: LayerShellQt.Window.AnchorTop`, `margins.top: 8`) vs actual on-screen placement in KDE Plasma `6.8.4` (confirm whether the window is actually at the top or bottom and why `Main.qml` appeared near the bottom in the user's screenshot).

### 3. Second `Ctrl+Alt+Space` Dictation Session Outputs Nothing (`daemon/`)
- **Symptom**: First dictation works (`Ctrl+Alt+Space` -> speak -> `Ctrl+Alt+Space`). If the user stops with `Ctrl+Alt+Space`, then presses `Ctrl+Alt+Space` again and speaks, nothing is typed/output.
- **Where to look** (not yet reproduced with live stderr logs; inspect `murmurd` stderr while doing 2 consecutive `Ctrl+Alt+Space` dictations):
  - `daemon/src/main.rs:171-276`: `CaptureHandle::start()` is recreated on every `Idle -> Listening` transition and dropped (`capture.take()`) on stop. Check whether PipeWire/`cpal` fails or stalls on 2nd stream open, or if `raw_pcm` / `vad` / `agc` behaves differently on run #2.
  - `daemon/src/inject.rs:192-291`: Check whether `EisSession` (`reis` / `RemoteDesktop`) gets `DevicePaused` / `Disconnected` or stops injecting after the first `start_emulating` / `stop_emulating` cycle (and verify why neither EIS nor `wl-copy` produced output on run #2).
  - `daemon/src/vad.rs:168-189` & `daemon/src/portal.rs:55-82`: Confirm `GlobalShortcuts` fires `Activated` on run #2, `vad` transitions `Idle -> Listening -> Speaking`, and `Finalize` returns non-empty text.

---

## Quick Verification Commands for Next Chat

- Reproduce & inspect live daemon logs for Issue #3:
  ```bash
  /home/sky/Documents/CODE/Murmur/run.sh
  ```
- Reload updated KWin effect after fixing Issues #1 and #2:
  ```bash
  cmake --build /home/sky/Documents/CODE/Murmur/ui/murmur_glass/build -j$(nproc)
  sudo cmake --install /home/sky/Documents/CODE/Murmur/ui/murmur_glass/build
  qdbus6 org.kde.KWin /Effects org.kde.kwin.Effects.unloadEffect murmur_glass
  qdbus6 org.kde.KWin /Effects org.kde.kwin.Effects.loadEffect murmur_glass
  ```
- Rebuild `murmur-ui` / `murmurd`:
  ```bash
  /usr/lib/qt6/bin/qsb --qt6 -o /home/sky/Documents/CODE/Murmur/ui/murmur-ui/shaders/pill.vert.qsb /home/sky/Documents/CODE/Murmur/ui/murmur-ui/shaders/pill.vert
  /usr/lib/qt6/bin/qsb --qt6 -o /home/sky/Documents/CODE/Murmur/ui/murmur-ui/shaders/pill.frag.qsb /home/sky/Documents/CODE/Murmur/ui/murmur-ui/shaders/pill.frag
  make -C /home/sky/Documents/CODE/Murmur/ui/murmur-ui -j$(nproc)
  cargo test --manifest-path /home/sky/Documents/CODE/Murmur/daemon/Cargo.toml
  cargo build --release --manifest-path /home/sky/Documents/CODE/Murmur/daemon/Cargo.toml
  ```
