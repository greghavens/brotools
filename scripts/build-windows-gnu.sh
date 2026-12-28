#!/usr/bin/env bash
# Local Linux x86_64 cross build. Supply an LLVM-MinGW prefix in .local/mingw
# and an installed Rust x86_64-pc-windows-gnu target. No global toolchain changes.
set -eu
export PATH="$PWD/.local/mingw/bin:$PATH"
if test -d .local/rustup/toolchains/stable-x86_64-unknown-linux-gnu; then
    export RUSTUP_HOME="$PWD/.local/rustup" RUSTUP_TOOLCHAIN=stable
fi
test -x .local/mingw/bin/x86_64-w64-mingw32-gcc
libs=.local/mingw/x86_64-w64-mingw32/lib
if ! test -e "$libs/libgcc.a"; then
    builtins=("$PWD"/.local/mingw/lib/clang/*/lib/windows/libclang_rt.builtins-x86_64.a)
    test -f "${builtins[0]}"
    ln -s "${builtins[0]}" "$libs/libgcc.a"
fi
if ! test -e "$libs/libgcc_eh.a"; then
    test -f "$libs/libunwind.a"
    ln -s libunwind.a "$libs/libgcc_eh.a"
fi
cargo build --target x86_64-pc-windows-gnu --locked --release
