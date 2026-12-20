#!/bin/sh
# Usage: cargo build --release && sudo packaging/install.sh [--uninstall]
# DESTDIR is only for testing the file layout in a temporary root.
set -eu
cd "$(dirname "$0")/.."
ROOT="${DESTDIR:-}"

files="/usr/local/bin/glasskeyd /usr/local/bin/glasskey-ui
/etc/dbus-1/system.d/io.github.glasskey.conf
/usr/share/polkit-1/actions/io.github.glasskey.policy
/etc/systemd/system/glasskeyd.service
/usr/local/share/applications/glasskey.desktop
/usr/local/lib/fcitx5/libglasskey_bridge.so
/usr/local/share/fcitx5/addon/glasskey-bridge.conf"

if [ "${1:-}" = "--uninstall" ]; then
    if [ -z "$ROOT" ]; then
        systemctl disable --now glasskeyd.service || true
    fi
    for file in $files; do
        rm -f "$ROOT$file"
    done
    if [ -z "$ROOT" ]; then
        systemctl daemon-reload
        systemctl reload dbus.service || true
    fi
    exit 0
fi

for bin in glasskeyd glasskey-ui; do
    install -Dm755 "target/release/$bin" "$ROOT/usr/local/bin/$bin"
done

# Build the optional thin Fcitx5 bridge addon when Fcitx5 headers are available.
if command -v g++ >/dev/null 2>&1 \
    && command -v pkg-config >/dev/null 2>&1 \
    && pkg-config --exists Fcitx5Core; then
    g++ -std=c++20 -O2 -fPIC -shared \
        packaging/fcitx5/glasskey-bridge.cpp \
        -o target/release/libglasskey_bridge.so \
        $(pkg-config --cflags --libs Fcitx5Core)
fi
install -Dm644 packaging/io.github.glasskey.conf "$ROOT/etc/dbus-1/system.d/io.github.glasskey.conf"
install -Dm644 packaging/io.github.glasskey.policy "$ROOT/usr/share/polkit-1/actions/io.github.glasskey.policy"
install -Dm644 packaging/glasskeyd.service "$ROOT/etc/systemd/system/glasskeyd.service"
install -Dm644 packaging/glasskey.desktop "$ROOT/usr/local/share/applications/glasskey.desktop"
if [ -f target/release/libglasskey_bridge.so ]; then
    install -Dm755 target/release/libglasskey_bridge.so "$ROOT/usr/local/lib/fcitx5/libglasskey_bridge.so"
    install -Dm644 packaging/fcitx5/glasskey-bridge.conf "$ROOT/usr/local/share/fcitx5/addon/glasskey-bridge.conf"
fi

if [ -n "$ROOT" ]; then
    exit 0
fi
systemctl daemon-reload
systemctl reload dbus.service
systemctl reenable glasskeyd.service
systemctl restart glasskeyd.service
