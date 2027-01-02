#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PREFIX="${PREFIX:-$HOME/.local}"
DESTDIR=""
NO_BUILD=0
NO_KWIN=0
UNINSTALL=0

usage() {
    cat <<'EOF'
Usage: ./install.sh [options]
  --prefix <dir>    Install prefix (default: ~/.local)
  --destdir <dir>   Staging root for packaging (default: empty)
  --no-build        Skip building from source (require existing binaries)
  --no-kwin         Skip building/installing KWin glass plugin
  --uninstall       Remove installed Murmur files from prefix
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --prefix) PREFIX="$2"; shift 2 ;;
        --destdir) DESTDIR="$2"; shift 2 ;;
        --no-build) NO_BUILD=1; shift ;;
        --no-kwin) NO_KWIN=1; shift ;;
        --uninstall) UNINSTALL=1; shift ;;
        -h|--help) usage; exit 0 ;;
        *) echo "Unknown option: $1" >&2; usage; exit 2 ;;
    esac
done

TARGET_ROOT="${DESTDIR}${PREFIX}"
BIN_DIR="$TARGET_ROOT/bin"
SHARE_DIR="$TARGET_ROOT/share/murmur"
APPS_DIR="$TARGET_ROOT/share/applications"

if [[ -z "$DESTDIR" && "$PREFIX" == "$HOME/.local" ]]; then
    UNIT_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
else
    UNIT_DIR="$TARGET_ROOT/lib/systemd/user"
fi

if [[ $UNINSTALL -eq 1 ]]; then
    systemctl --user disable --now murmur.service 2>/dev/null || true
    rm -f "$BIN_DIR/murmurd" "$BIN_DIR/murmur" "$BIN_DIR/murmur-ui" "$BIN_DIR/murmur-run"
    rm -f "$APPS_DIR/dev.murmur.Murmur.desktop" "$UNIT_DIR/murmur.service"
    rm -rf "$SHARE_DIR"
    rm -f "$TARGET_ROOT/lib/qt6/plugins/kwin/effects/plugins/murmur_glass.so" \
          "$TARGET_ROOT/lib64/qt6/plugins/kwin/effects/plugins/murmur_glass.so"
    if [[ -z "$DESTDIR" ]] && command -v systemctl >/dev/null 2>&1; then
        systemctl --user daemon-reload 2>/dev/null || true
    fi
    echo "Uninstalled Murmur from $TARGET_ROOT"
    exit 0
fi

# Resolve source vs portable-tarball layout; build from source if needed.
if [[ -f "$ROOT/daemon/Cargo.toml" ]]; then
    if [[ $NO_BUILD -eq 0 ]]; then
        cargo build --release --locked --manifest-path "$ROOT/daemon/Cargo.toml"
        (cd "$ROOT/ui/murmur-ui" && qmake6 murmur-ui.pro && make -j"$(nproc)")
        if [[ $NO_KWIN -eq 0 ]]; then
            cmake -S "$ROOT/ui/murmur_glass" -B "$ROOT/ui/murmur_glass/build" -DCMAKE_BUILD_TYPE=Release
            cmake --build "$ROOT/ui/murmur_glass/build" -j"$(nproc)"
        fi
    fi
    MURMURD_BIN="$ROOT/daemon/target/release/murmurd"
    MURMUR_BIN="$ROOT/daemon/target/release/murmur"
    UI_BIN="$ROOT/ui/murmur-ui/murmur-ui"
    DESKTOP_SRC="$ROOT/daemon/dev.murmur.Murmur.desktop"
    SERVICE_SRC="$ROOT/packaging/murmur.service"
else
    MURMURD_BIN="$ROOT/murmurd"
    MURMUR_BIN="$ROOT/murmur"
    UI_BIN="$ROOT/murmur-ui"
    DESKTOP_SRC="$ROOT/dev.murmur.Murmur.desktop"
    SERVICE_SRC="$ROOT/murmur.service"
fi

for f in "$MURMURD_BIN" "$MURMUR_BIN" "$UI_BIN" "$ROOT/run.sh" "$DESKTOP_SRC" "$SERVICE_SRC"; do
    [[ -f "$f" ]] || { echo "Missing required file: $f" >&2; exit 1; }
done

install -Dm755 "$MURMURD_BIN" "$BIN_DIR/murmurd"
install -Dm755 "$MURMUR_BIN" "$BIN_DIR/murmur"
install -Dm755 "$UI_BIN" "$BIN_DIR/murmur-ui"
install -Dm755 "$ROOT/run.sh" "$BIN_DIR/murmur-run"

install -Dm644 "$ROOT/assets/models/nemo128.onnx" "$SHARE_DIR/assets/models/nemo128.onnx"
install -Dm644 "$ROOT/assets/sounds/start.wav" "$SHARE_DIR/assets/sounds/start.wav"
install -Dm644 "$ROOT/assets/sounds/end.wav" "$SHARE_DIR/assets/sounds/end.wav"

install -d "$APPS_DIR" "$UNIT_DIR"
sed "s|^Exec=murmurd\$|Exec=$PREFIX/bin/murmurd|" "$DESKTOP_SRC" > "$APPS_DIR/dev.murmur.Murmur.desktop"
chmod 644 "$APPS_DIR/dev.murmur.Murmur.desktop"
sed "s|@BINDIR@|$PREFIX/bin|g" "$SERVICE_SRC" > "$UNIT_DIR/murmur.service"
chmod 644 "$UNIT_DIR/murmur.service"

if [[ $NO_KWIN -eq 0 ]]; then
    if [[ -f "$ROOT/ui/murmur_glass/build/CMakeCache.txt" ]]; then
        DESTDIR="$DESTDIR" cmake --install "$ROOT/ui/murmur_glass/build" --prefix "$PREFIX"
    elif [[ -f "$ROOT/murmur_glass.so" ]]; then
        install -Dm755 "$ROOT/murmur_glass.so" "$TARGET_ROOT/lib/qt6/plugins/kwin/effects/plugins/murmur_glass.so"
    fi
fi

if [[ -z "$DESTDIR" ]]; then
    command -v kbuildsycoca6 >/dev/null 2>&1 && kbuildsycoca6 >/dev/null 2>&1 || true
    command -v systemctl >/dev/null 2>&1 && systemctl --user daemon-reload 2>/dev/null || true
    echo "Installed Murmur to $PREFIX"
    echo "  Enable daemon: systemctl --user enable --now murmur.service"
    if [[ "$PREFIX" != "/usr" && $NO_KWIN -eq 0 ]]; then
        echo "  KWin note: ensure QT_PLUGIN_PATH includes $PREFIX/lib/qt6/plugins (or install murmur_glass.so system-wide) and relogin Plasma."
    fi
fi
