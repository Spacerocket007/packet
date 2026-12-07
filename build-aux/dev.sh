#!/usr/bin/env bash
# Fast development loop for Packet, inside the Flatpak SDK.
#
# flatpak-builder --force-clean rebuilds everything (all crates, ~2-3 min).
# This script builds once, then only recompiles what changed (~20-60 s):
# the build tree (_build/) and the crate cache (_build/cargo-home) are kept.
#
#   build-aux/dev.sh build        update + incremental build
#   build-aux/dev.sh run [VAR=x]  run the dev build (extra env vars allowed)
#   build-aux/dev.sh clean        start over
set -euo pipefail
cd "$(dirname "$0")/.."

MANIFEST=build-aux/io.github.spacerocket007.Packet.Devel.json
APPDIR=.flatpak-dev/app

# Build commands run in the SDK with the source folder mounted and as the
# working directory (flatpak-builder --run does not mount it).
sdk_build() {
    flatpak build --with-appdir --allow=devel --share=network \
        --filesystem="$PWD" --build-dir="$PWD" \
        --env=PATH=/app/bin:/usr/bin:/usr/lib/sdk/rust-stable/bin:/usr/lib/sdk/llvm20/bin \
        --env=CARGO_REGISTRIES_CRATES_IO_PROTOCOL=sparse \
        --env=CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=clang \
        --env=CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS=-Clink-arg=-fuse-ld=/usr/lib/sdk/rust-stable/bin/mold \
        "$APPDIR" "$@"
}
# The app runs with the manifest's permissions, plus the display passed in
# explicitly (fallback-x11 can leave it without one under flatpak build).
sdk_run() {
    mapfile -t PERMS < <(python3 -c 'import json,sys
for a in json.load(open(sys.argv[1]))["finish-args"]:
    print("--socket=x11" if a == "--socket=fallback-x11" else a)' "$MANIFEST")
    flatpak build --with-appdir --allow=devel "${PERMS[@]}" \
        --env=WAYLAND_DISPLAY="${WAYLAND_DISPLAY:-wayland-0}" --env=DISPLAY="${DISPLAY:-:0}" \
        "$APPDIR" "$@"
}

case "${1:-build}" in
build)
    if [ ! -d "$APPDIR/files" ]; then
        echo ">> First time: building the dependencies (protoc, blueprint-compiler)"
        flatpak-builder --user --install-deps-from=flathub --force-clean \
            --state-dir=.flatpak-dev/state --stop-at=packet "$APPDIR" "$MANIFEST"
    fi
    if [ ! -f _build/build.ninja ]; then
        rm -rf _build
        sdk_build meson setup "$PWD/_build" "$PWD" --prefix=/app -Dprofile=development
    fi
    sdk_build nice -n 19 ninja -C "$PWD/_build" install
    ;;
run)
    shift
    sdk_run env RUST_LOG=packet=debug,rqs_lib=debug "$@" packet
    ;;
clean)
    rm -rf _build .flatpak-dev
    ;;
*)
    echo "usage: $0 build|run [VAR=value ...]|clean" >&2
    exit 1
    ;;
esac
