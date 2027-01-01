# Stage 03 — Liquid-Glass UI & KWin Effect: Open Issues

## 1. Live KWin Plugin Reload Hazard (Why Live Desktop Still Showed Old Trails)

- **Observed behavior**: After running `sudo cmake --install` and `qdbus6 org.kde.KWin /Effects unloadEffect/loadEffect murmur_glass`, the live desktop still showed the pill at the bottom of the screen over the input box with persistent frame trails and falling-droplet glare. Pressing `Meta+Shift+S` (Spectacle) forced a full-screen repaint and immediately wiped the trails.
- **Root cause verified**:
  1. `murmur_glass.so` (`16:16:39`, `69520` bytes) was installed to `/usr/lib/qt6/plugins/kwin/effects/plugins/murmur_glass.so`.
  2. However, Qt6 `QPluginLoader` / KWin `PluginEffectLoader` does **not** `dlclose()` plugin shared objects on `unloadEffect`. Overwriting/replacing the `.so` while `kwin_wayland` is running leaves the old `.so` mapped in memory (`loadEffect` re-instantiates the old `14:53` effect). Verified in `kwin_wayland --virtual` (in-place overwrite after `unloadEffect` crashed `kwin_wayland`).
  3. Meanwhile, in isolated `kwin_wayland --virtual` starting fresh with the rebuilt `murmur_glass.so`:
     - `Main.qml` sends `zwlr_layer_surface_v1.set_anchor(1)` (`AnchorTop`), `set_margin(8, 0, 0, 0)`, `set_size(320, 120)`.
     - `MurmurGlassEffect::drawWindow` (`ui/murmur_glass/murmur_glass.cpp:308-338`) renders top-center with upright background refraction, clean mid-drop detachment, and zero post-dismiss trails.

## 2. Verification Tasks After Plasma Session Restart

1. Log out and back in (or restart the Plasma Wayland session) so `kwin_wayland` loads `/usr/lib/qt6/plugins/kwin/effects/plugins/murmur_glass.so` from disk.
2. Run `./run.sh` and trigger `Ctrl+Alt+Space` repeatedly over changing/scrolling windows (terminal, browser, IDE).
3. Confirm:
   - Pill renders at top-center (`margins.top: 8`), never bottom.
   - Refracted pixels match the area directly behind the pill with no Y-inversion.
   - Zero trails or lingering glare remain during listening/speaking pulses, water-drop exit, or after dismiss without needing `Meta+Shift+S`.
4. **If any trail still remains on `eDP-1` (`EglGbmBackend`) after logout/login**:
   - Check `renderTarget.transform()` vs `rtTransform = 6` (`FlipY`) seen in `--virtual`, and inspect `prePaintScreen` (`ui/murmur_glass/murmur_glass.cpp:235-246`) for damage when `murmur-ui` transitions `visible: true -> false` or shrinks.
