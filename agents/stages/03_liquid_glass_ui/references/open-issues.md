# Stage 03 — Liquid-Glass UI & KWin Effect: Open Issues

## 1. Live KWin Plugin Reload Hazard (Why Live Desktop Still Showed Old Trails)

- **Observed behavior**: After running `sudo cmake --install` and `qdbus6 org.kde.KWin /Effects unloadEffect/loadEffect murmur_glass`, the live desktop still showed the pill at the bottom of the screen over the input box with persistent frame trails and falling-droplet glare. Pressing `Meta+Shift+S` (Spectacle) forced a full-screen repaint and immediately wiped the trails.
- **Root cause verified**:
  1. `murmur_glass.so` (`16:16:39`, `69520` bytes) was installed to `/usr/lib/qt6/plugins/kwin/effects/plugins/murmur_glass.so`.
  2. However, Qt6 `QPluginLoader` / KWin `PluginEffectLoader` does **not** `dlclose()` plugin shared objects on `unloadEffect`. Overwriting/replacing the `.so` while `kwin_wayland` is running leaves the old `.so` mapped in memory (`loadEffect` re-instantiates the old `14:53` effect). Verified in `kwin_wayland --virtual` (in-place overwrite after `unloadEffect` crashed `kwin_wayland`).
  3. Meanwhile, in isolated `kwin_wayland --virtual` starting fresh with the rebuilt `murmur_glass.so`:
     - `Main.qml` sends `zwlr_layer_surface_v1.set_anchor(1)` (`AnchorTop`), `set_margin(8, 0, 0, 0)`, `set_size(320, 120)`.
     - `MurmurGlassEffect::drawWindow` (`ui/murmur_glass/murmur_glass.cpp:308-338`) renders top-center with upright background refraction, clean mid-drop detachment, and zero post-dismiss trails.

## 2. Verification Status (Resolved in `45a7fe8`)

- User restarted Plasma Wayland session and verified on live `eDP-1` (`EglGbmBackend`):
  - Pill renders top-center (`margins.top: 8`), upright refraction, clean water-drop exit, zero ghost trails without needing `Meta+Shift+S`.
- **Remaining operational caveat**: whenever [`murmur_glass.cpp`](file:///home/sky/Documents/CODE/Murmur/ui/murmur_glass/murmur_glass.cpp) / [`murmur_glass.h`](file:///home/sky/Documents/CODE/Murmur/ui/murmur_glass/murmur_glass.h) is rebuilt and reinstalled, a Plasma logout/login is required to reload the updated `.so` from disk.
