#!/usr/bin/env bash
# Builds the Packet panel applet and installs it for this user (COSMIC only).
# Needs Rust (https://rustup.rs) and a few build packages, installed below.
set -euo pipefail
cd "$(dirname "$0")"

if [[ "${XDG_CURRENT_DESKTOP:-}" != *COSMIC* ]]; then
    echo "This applet is for the COSMIC desktop; you're on '${XDG_CURRENT_DESKTOP:-unknown}'." >&2
    echo "Elsewhere, use Packet's tray icon instead." >&2
    exit 1
fi

if ! command -v cargo >/dev/null; then
    echo "Rust isn't installed. Install it with:" >&2
    echo "  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh" >&2
    exit 1
fi

# Libraries libcosmic builds against (Pop!_OS / Ubuntu names).
if command -v apt >/dev/null; then
    missing=()
    for p in pkg-config libxkbcommon-dev libwayland-dev libexpat1-dev libfontconfig-dev libfreetype-dev; do
        dpkg -s "$p" >/dev/null 2>&1 || missing+=("$p")
    done
    if ((${#missing[@]})); then
        echo "Installing build packages: ${missing[*]}"
        sudo apt install -y "${missing[@]}"
    fi
fi

cargo build --release

bin="$HOME/.local/bin/cosmic-applet-packet"
mkdir -p "$HOME/.local/bin" "$HOME/.local/share/applications" \
    "$HOME/.local/share/icons/hicolor/scalable/apps"
install -m755 target/release/cosmic-applet-packet "$bin"
sed "s|^Exec=.*|Exec=$bin|" data/io.github.nozwock.Packet.CosmicApplet.desktop \
    > "$HOME/.local/share/applications/io.github.nozwock.Packet.CosmicApplet.desktop"
install -m644 data/io.github.nozwock.Packet.CosmicApplet-symbolic.svg \
    data/io.github.nozwock.Packet.CosmicApplet-attention-symbolic.svg \
    "$HOME/.local/share/icons/hicolor/scalable/apps/"

echo
echo "Installed. Add it to the panel: Settings → Desktop → Panel → Configure panel applets → Add applet → Packet."
echo "If it isn't listed yet, log out and back in."
