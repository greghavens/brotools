#!/usr/bin/env bash
# Build the AppImage inside the old base system. Needs Podman or Docker.
# Usage: packaging/linux/build.sh. Set FEATURES to turn on cargo features.
set -euo pipefail
cd "$(dirname "$0")/../.."
engine=$(command -v podman || command -v docker)
image=brotools-appimage-base
"$engine" build -t "$image" --build-arg RUST="$(cat packaging/rust-version)" \
  -f packaging/linux/Containerfile packaging/linux
mkdir -p target/linux-package/registry
"$engine" run --rm --security-opt label=disable -v "$PWD:/src" \
  -v "$PWD/target/linux-package/registry:/root/.cargo/registry" \
  -e CARGO_TARGET_DIR=target/linux-package -e FEATURES="${FEATURES:-}" \
  "$image" packaging/linux/appimage.sh
