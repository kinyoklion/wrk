#!/usr/bin/env bash
# Build wrk's .deb and .rpm (both frontends: wrk, wrk-md, wrk-gui) inside
# containers, so the host needs nothing but docker or podman.
#
#   packaging/build-packages.sh [deb|rpm|all]     → dist/*.deb, dist/*.rpm
#
# The .deb is built on Debian bookworm (glibc 2.36: installs on Debian 12+ and
# Ubuntu 22.10+); the .rpm on Fedora (current release). Each container uses its
# own cargo cache under target/packaging/, so reruns are incremental. NixOS uses
# the flake instead: `nix build .#wrk-gui`.
set -euo pipefail

what=${1:-all}
root=$(cd "$(dirname "$0")/.." && pwd)
engine=${CONTAINER_ENGINE:-$(command -v podman || command -v docker)}
mkdir -p "$root/dist" "$root/target/packaging"

# Debian's and Fedora's rustc are older than gpui needs, so take rustup's.
rustup='curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable >/dev/null && . /cache/cargo/env'
build='cargo build --release --locked -p wrk -p wrk-md -p wrk-gui'

run() { # image, cache-name, script
    "$engine" run --rm \
        -v "$root:/src" -w /src \
        -v "$root/target/packaging/$2:/cache" \
        -e CARGO_HOME=/cache/cargo -e RUSTUP_HOME=/cache/rustup \
        -e CARGO_TARGET_DIR=/src/target/packaging/$2/target \
        "$1" bash -euo pipefail -c "$3"
}

if [[ $what == deb || $what == all ]]; then
    run debian:bookworm deb "
        apt-get update -qq
        apt-get install -y -qq --no-install-recommends ca-certificates curl git \
            build-essential pkg-config cmake clang \
            libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libvulkan-dev \
            libfontconfig-dev libfreetype-dev libxcb1-dev libx11-xcb-dev dpkg-dev >/dev/null
        $rustup
        $build
        cargo install --locked cargo-deb >/dev/null 2>&1 || true
        cargo deb -p wrk-gui --no-build --output /src/dist/
        # Back to whoever owns the checkout (right under rootless docker too).
        chown -R \$(stat -c %u:%g /src) /src/dist /src/target/packaging/deb
    "
fi

if [[ $what == rpm || $what == all ]]; then
    run fedora:latest rpm "
        dnf install -y -q git gcc gcc-c++ pkgconf-pkg-config cmake clang \
            libxkbcommon-devel libxkbcommon-x11-devel wayland-devel vulkan-loader-devel \
            fontconfig-devel freetype-devel libxcb-devel libX11-devel >/dev/null
        $rustup
        $build
        cargo install --locked cargo-generate-rpm >/dev/null 2>&1 || true
        cargo generate-rpm -p crates/gui --target-dir /src/target/packaging/rpm/target -o /src/dist/
        # Back to whoever owns the checkout (right under rootless docker too).
        chown -R \$(stat -c %u:%g /src) /src/dist /src/target/packaging/rpm
    "
fi

ls -l "$root/dist"
