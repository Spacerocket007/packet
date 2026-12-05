#!/bin/bash
# One-time setup for Packet's fast transfers: installs the hotspot helper and
# lets the logged-in user run it without a password.
set -euo pipefail
cd "$(dirname "$0")"
if ! command -v hostapd >/dev/null; then
    if command -v apt >/dev/null; then sudo apt install -y hostapd
    elif command -v dnf >/dev/null; then sudo dnf install -y hostapd
    elif command -v pacman >/dev/null; then sudo pacman -S --needed hostapd
    else echo "Please install hostapd" >&2; exit 1; fi
fi
sudo install -D -m 755 -o root -g root packet-hotspot /usr/local/libexec/packet-hotspot
sudo install -D -m 644 -o root -g root io.github.nozwock.Packet.hotspot.policy \
    /usr/share/polkit-1/actions/io.github.nozwock.Packet.hotspot.policy
echo "Done: Packet can now start its hotspot for fast transfers."
