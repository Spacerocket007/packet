#!/bin/bash
# One-time setup for Packet's fast transfers without Wi-Fi (the same as the
# "Set Up" button in Packet's preferences).
set -euo pipefail
dir="$(cd "$(dirname "$0")" && pwd)"
sudo sh "$dir/setup-root.sh" "$dir"
