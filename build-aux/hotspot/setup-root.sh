#!/bin/sh
# Installs Packet's hotspot helper. Runs as root (from Packet through pkexec,
# or from install.sh through sudo). $1: the folder holding the helper files.
set -eu
src=${1:?usage: setup-root.sh FOLDER}

pkg_install() {
    if command -v apt-get >/dev/null 2>&1; then DEBIAN_FRONTEND=noninteractive apt-get install -y "$1"
    elif command -v dnf >/dev/null 2>&1; then dnf install -y "$2"
    elif command -v pacman >/dev/null 2>&1; then pacman -S --needed --noconfirm "$2"
    elif command -v zypper >/dev/null 2>&1; then zypper --non-interactive install "$2"
    else echo "Please install $2 with your package manager" >&2; exit 1; fi
}
command -v hostapd >/dev/null 2>&1 || pkg_install hostapd hostapd
command -v dnsmasq >/dev/null 2>&1 || pkg_install dnsmasq-base dnsmasq
command -v iw >/dev/null 2>&1 || pkg_install iw iw

install -D -m 755 -o root -g root "$src/packet-hotspot" /usr/local/libexec/packet-hotspot
install -D -m 644 -o root -g root "$src/io.github.spacerocket007.Packet.hotspot.policy" \
    /usr/share/polkit-1/actions/io.github.spacerocket007.Packet.hotspot.policy
echo "Packet can now start its hotspot for fast transfers."
