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
/usr/local/share/applications/glasskey.desktop"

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
install -Dm644 packaging/io.github.glasskey.conf "$ROOT/etc/dbus-1/system.d/io.github.glasskey.conf"
install -Dm644 packaging/io.github.glasskey.policy "$ROOT/usr/share/polkit-1/actions/io.github.glasskey.policy"
install -Dm644 packaging/glasskeyd.service "$ROOT/etc/systemd/system/glasskeyd.service"
install -Dm644 packaging/glasskey.desktop "$ROOT/usr/local/share/applications/glasskey.desktop"

if [ -n "$ROOT" ]; then
    exit 0
fi
systemctl daemon-reload
systemctl reload dbus.service
systemctl reenable glasskeyd.service
systemctl restart glasskeyd.service
