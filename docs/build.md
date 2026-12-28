---
title: Building from source
---

# Building from source

Only needed for development. Most people should install a release.

## Build and run

Use Rust 1.94 or newer, Cargo and a native linker. On Linux install the distribution's ALSA development files and pkg-config. On the inspected x86_64 Bazzite system, source `scripts/bazzite-env.sh` once from the repository root to use the existing ALSA runtime. A working OpenGL display and a desktop portal for file selection are required on Linux.

```sh
cargo build --release --locked
cargo run --release --locked
```

The native executable is `target/release/brotools` or `target\release\brotools.exe` on Windows. The Linux build has been run locally. Windows x64 and both Mac architectures have passed cross-target checks. Native runtime qualification remains open.

## Local build outputs

The local Linux executable is in `target/release/`. A Windows GNU cross-build produces `target/x86_64-pc-windows-gnu/release/brotools.exe`. See [testing](https://github.com/greghavens/brotools/blob/main/TESTING.md) for the toolchain. A Windows native build uses Cargo directly. On Mac, run `packaging/macos/bundle.sh` for a local development app. These are engineering builds without distribution signing or qualification.
