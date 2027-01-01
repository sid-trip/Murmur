# Stage 03 — Qt6 QML Liquid-Glass UI & KWin Refraction Effect Report

## 1. Deliverables & File Paths

### 1.1 `ui/murmur-ui/` (Qt6 QML + LayerShellQt Dynamic Island Overlay)
- `ui/murmur-ui/murmur-ui.pro` — `qmake6` project (`QT += quick network`, `CONFIG += c++17`, `QMAKE_EXTRA_TARGETS` invoking `/usr/lib/qt6/bin/qsb --qt6` for `.vert`/`.frag` -> `.qsb`).
- `ui/murmur-ui/src/main.cpp` (42 LOC) — sets `QT_WAYLAND_SHELL_INTEGRATION=layer-shell` before `QGuiApplication`, parses `--demo` and `--socket <path>`, loads `qrc:/qml/Main.qml`, applies off-surface `QRegion(-1, -1, 1, 1)` input mask to the root `QQuickWindow` for full Wayland click-through.
- `ui/murmur-ui/src/MurmurBridge.h` / `src/MurmurBridge.cpp` (72 + 200 LOC) — `QLocalSocket` client to `$XDG_RUNTIME_DIR/murmur.sock` (with `200ms..2000ms` exponential reconnect backoff), NDJSON line parser for `state`, `level`, `dismiss`, and `error` events per `agents/shared/ipc-contract.md`, plus `--demo` local state cycler (`listening -> speaking -> finalizing -> drop`).
- `ui/murmur-ui/qml/Main.qml` — `Window` (`320x120`, transparent, `Qt.FramelessWindowHint | Qt.WindowDoesNotAcceptFocus | Qt.WindowTransparentForInput`) configured with `org.kde.layershell 1.0` (`LayerOverlay`, `AnchorTop`, `KeyboardInteractivityNone`, `activateOnShow: false`, `exclusionZone: -1`, `scope: "murmur-pill"`, `wantsToBeOnActiveScreen: true`). Runs `FrameAnimation` only while `root.visible` is true (`0%` idle render cost).
- `ui/murmur-ui/shaders/pill.vert` + `shaders/pill.frag` (baked to `pill.vert.qsb`, `pill.frag.qsb`) — clear liquid-glass capsule SDF (`~44px` resting height inside `320x120` runway), Schlick Fresnel rim with subtle RGB edge dispersion, audio-reactive dual-harmonic wave (`uRms`, `uVad`, `uState`), error rim pulse, `fade` retract (`240ms`), and `drop` water-drop exit (`310ms`: horizontal contraction -> belly sag -> `smin` surface-tension neck pinch-off -> gravity acceleration).
- `ui/murmur-ui/qml.qrc` — embeds `qml/Main.qml` and `.qsb` shaders directly into `ui/murmur-ui/murmur-ui`.

### 1.2 `ui/murmur_glass/` (Companion KWin 6.8.4 Refraction Effect)
- `ui/murmur_glass/CMakeLists.txt` — C++23 plugin target linking `KWin::kwin`, `Qt6::Core`, `Qt6::Gui`, `KF6::CoreAddons`, `KF6::ConfigCore`, installing to `kwin/effects/plugins`.
- `ui/murmur_glass/metadata.json` — `KPlugin` metadata (`EnabledByDefault: true`, `GPL-2.0-or-later`).
- `ui/murmur_glass/murmur_glass.h` / `murmur_glass.cpp` — `KWin::MurmurGlassEffect` (`KWIN_EFFECT_FACTORY_SUPPORTED`):
  - Matches `scope == "murmur-pill"` via `effects->waylandDisplay()->findChild<LayerShellV1Interface *>()` (`surfaceCreated` + `aboutToBeDestroyed`), with `EffectWindow::windowClass()` fallback (`"murmur-ui"`).
  - Marks the window translucent in `prePaintWindow`.
  - In `drawWindow`: blits the background behind the window via `GLFramebuffer::blitFromRenderTarget` (`GLFramebuffer::blitFromFramebuffer`), renders the `murmur-ui` window into `m_fgFbo` with a fresh identity `WindowPaintData`, and composites a `#version 320 es` Snell's-law convex lens + RGB chromatic dispersion pass using screen-space UV transforms and multi-ring `glassMask` silhouette normals (details in §3).

---

## 2. Build & Verification Results

### 2.1 `ui/murmur-ui/` (Built & Verified)
1. **Shader baking (`/usr/lib/qt6/bin/qsb --qt6`)**:
   - `pill.vert.qsb` (`1.5K`) and `pill.frag.qsb` (`11K`) compiled cleanly with exit code `0`.
2. **Binary build (`qmake6 murmur-ui.pro && make -j$(nproc)`)**:
   - Built `/home/sky/Documents/CODE/Murmur/ui/murmur-ui/murmur-ui` cleanly with zero warnings/errors (`exit 0`).
3. **Offscreen QML + mock IPC socket test (`QT_QPA_PLATFORM=offscreen`)**:
   - `./murmur-ui --demo` (2s) and Python mock Unix socket test (`./murmur-ui --socket ...` streaming `state`, `level`, `dismiss: drop`, `error`, `dismiss: fade`) ran with zero QML or shader errors.
4. **Live Wayland + OpenGL verification (`WAYLAND_DISPLAY=wayland-1`)**:
   - Ran `QSG_INFO=1 QT_LOGGING_RULES="layershellqt.debug=true" ./murmur-ui --demo` (`0.7s`): initialized `LayerShellQt` surface cleanly (no `not a wayland window` warning), created Qt RHI OpenGL 4.6 context on `Mesa Intel(R) Iris(R) Xe Graphics (RPL-U)` (`Alpha channel requested = yes`, `vsync: 16.65 ms`), zero QML or shader compilation errors. (Informational portal log noted because `dev.murmur.Murmur.desktop` is not yet installed.)

### 2.2 `ui/murmur_glass/` (Built & Verified)
1. **CMake fix (`ui/murmur_glass/CMakeLists.txt`)**:
   - Added `Widgets` to `find_package(Qt6 6.11.0 REQUIRED COMPONENTS Core Gui Quick Widgets)` because `/usr/lib/cmake/KWin/KWinTargets.cmake` declares `Qt6::Widgets` in the `KWin::kwin` link interface.
2. **CMake Release configure & build (`cmake -B build -DCMAKE_BUILD_TYPE=Release && cmake --build build -j$(nproc)`)**:
   - Configured with `ECM 6.30.0`, `Qt6 6.12.1`, `KF6 6.33.0`, `KWin`, `Wayland_Server 1.26.0`, `epoxy 1.5.10`, `Libdrm 2.4.134`, `Vulkan 1.4.370` (`0.6s` on incremental configure).
   - Built `[100%] Linking CXX shared module bin/kwin/effects/plugins/murmur_glass.so` -> `[100%] Built target murmur_glass` (`exit 0`).
   - Built `.so` path: `/home/sky/Documents/CODE/Murmur/ui/murmur_glass/build/bin/kwin/effects/plugins/murmur_glass.so` (`59K`).
   - Verified plugin metadata & factory symbols via `nm -D` (`qt_plugin_instance`, `qt_plugin_query_metadata_v2`) and `strings` (`KWin::murmur_glass_factory`, `KWin::MurmurGlassEffect`, `Murmur Liquid Glass`, `EnabledByDefault`).
3. **Undefined symbol check (`ldd -r`)**:
   - `ldd -r /home/sky/Documents/CODE/Murmur/ui/murmur_glass/build/bin/kwin/effects/plugins/murmur_glass.so` exited `0` with zero `undefined symbol` / `not found` lines (`ZERO_UNDEFINED_SYMBOLS`).
4. **Staging install & `kwin_wayland` plugin load verification**:
   - Staged with `DESTDIR=/home/sky/Documents/CODE/Murmur/ui/murmur_glass/stage cmake --install build` -> `/home/sky/Documents/CODE/Murmur/ui/murmur_glass/stage/usr/lib/qt6/plugins/kwin/effects/plugins/murmur_glass.so`.
   - Ran isolated `kwin_wayland --virtual --socket murmur-kwin-test --no-lockscreen --no-global-shortcuts --no-kactivities --width 640 --height 480` with `QT_PLUGIN_PATH="/home/sky/Documents/CODE/Murmur/ui/murmur_glass/stage/usr/lib/qt6/plugins:/usr/lib/qt6/plugins"` and `murmur-ui --demo` (no `$XDG_RUNTIME_DIR/murmur.sock` touched):
     - KWin initialized OpenGL compositing on `/dev/dri/renderD128: Intel® Iris® Xe Graphics` and logged `kwin_core: Successfully loaded plugin effect:  "murmur_glass"` with zero shader compile/link errors.
5. **Install instructions**:
   - System-wide install (into `/usr/lib/qt6/plugins/kwin/effects/plugins/murmur_glass.so` for the active Plasma session):
     ```bash
     sudo cmake --install /home/sky/Documents/CODE/Murmur/ui/murmur_glass/build
     ```
   - Or user-local plugin path without `sudo` (ensure `QT_PLUGIN_PATH` includes `~/.local/lib/qt6/plugins:/usr/lib/qt6/plugins`, e.g., via `~/.config/environment.d/murmur-kwin.conf`):
     ```bash
     cmake --install /home/sky/Documents/CODE/Murmur/ui/murmur_glass/build --prefix ~/.local
     ```
   - Standalone demo preview (without `murmurd`):
     ```bash
     /home/sky/Documents/CODE/Murmur/ui/murmur-ui/murmur-ui --demo
     ```

---

## 3. Shader & Animation Fixes (Rebuild & Re-verification)

- **`ui/murmur_glass/murmur_glass.cpp`**:
  - Offscreen `drawWindow` pass into `m_fgFbo` now uses a fresh identity `WindowPaintData offscreenData;`, keeping `data` only on the final composited shader pass.
  - Fragment shader transforms all `uFgTex` / `uBgTex` samples via `(uFgMatrix * vec4(uv, 0.0, 1.0)).xy` and `(uBgMatrix * vec4(uv, 0.0, 1.0)).xy` from screen-top-down `vUv` (`+X` right, `+Y` down) so FBO Y-flip is consistent across axes.
  - Replaced static `domeNormal` (`r2 < 1.25` cliff) and raw `fg.a` gradient with a saturated `glassMask(uv) = clamp((a - 0.002) / 0.025, 0.0, 1.0)` and 4-ring (`2/6/11/16px`) outward gradient so refraction tracks the animated pill, width pulse, and falling droplet without wave boiling or rim inversion.
  - Updated fade/alpha compositing to `edgeCoverage = smoothstep(0.001, 0.025, fg.a)`, `refractStrength = clamp(fg.a / 0.06, 0.0, 1.0)`, and clamped `bgSampleUv` to `[0.001, 0.999]`.
- **`ui/murmur-ui/qml/Main.qml` & `ui/murmur-ui/shaders/pill.frag`**:
  - Restarting out of `"idle"` while `dropAnim` or `fadeAnim` is active now restarts `appearAnim` smoothly from `0.35 -> 1.0` instead of snapping `appearVal = 1.0`.
  - Reset `elapsed`, `smoothedRms`, `smoothedWidthRms`, and `smoothedVad` cleanly on hide/appear; added a slower asymmetric `uWidthRms` envelope for pill width (`targetHalfW`) separate from responsive `uRms` wave energy, and removed the `% 1000.0` jump on `elapsed`.
  - Removed the `max(..., 0.5)` / `1.0` floor and `1e4` discontinuity on `dPill` in `pill.frag`, fading/shrinking the draining top pill smoothly via `2.0 * smoothstep(0.85, 1.0, drain)`.
- **Rebuild & Re-verify**:
  - Re-baked `pill.vert.qsb` and `pill.frag.qsb` with `/usr/lib/qt6/bin/qsb --qt6`, rebuilt `ui/murmur-ui` (`qmake6 murmur-ui.pro && make -j$(nproc)`), and verified `QT_QPA_PLATFORM=offscreen ./murmur-ui --demo` exited with zero QML/shader errors.
  - Rebuilt `ui/murmur_glass/build` (`cmake --build build -j$(nproc)`), re-staged to `ui/murmur_glass/stage`, confirmed `ldd -r` reported `ZERO_UNDEFINED_SYMBOLS`, and verified `kwin_wayland --virtual --socket murmur-kwin-verify` with `murmur-ui --demo` loaded `"murmur_glass"` with OpenGL compositing and zero shader or QML errors.

---

## 4. Device-Coordinate & Trail Clipping Fix (`45a7fe8`, Live Verified)

- **`ui/murmur_glass/murmur_glass.h` & `ui/murmur_glass/murmur_glass.cpp`**:
  - Switched `dest` geometry to global device coordinates (eliminating double-Y inversion alongside `uBgMatrix`).
  - Added `prePaintScreen` damage expansion to cover animating/shrinking pill regions cleanly.
  - Enabled hardware `GL_SCISSOR_TEST` clipping around the pill rect during glass rendering.
- **Verification**:
  - Verified top-center positioning, upright background refraction, clean water-drop detachment, and zero post-dismiss trails in isolated `dbus-run-session kwin_wayland --virtual`.
  - Reinstalled `/usr/lib/qt6/plugins/kwin/effects/plugins/murmur_glass.so` (`69520` B) and confirmed clean rendering with zero ghost trails on live Plasma Wayland (`eDP-1`) after session restart. *(Reload note: `kwin_wayland` does not `dlclose()` plugins on `unloadEffect`, so rebuilding/reinstalling the `.so` requires a Plasma logout/login to take effect.)*
