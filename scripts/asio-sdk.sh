#!/usr/bin/env bash
# Fetch Steinberg's ASIO SDK for a Windows CI build. Its licence forbids
# passing it on, so it never enters the repository or a package.
# Usage: scripts/asio-sdk.sh NEW_DIR >> "$GITHUB_ENV"
set -euo pipefail
url=https://download.steinberg.net/sdk_downloads/ASIO-SDK_2.3.5_2026-12-10.zip
sum=ef5c3d2d6ce0ee83adfd90dad9fc1c77a7e0e82e46218312ff610919503d8da6
mkdir "$1"
cd "$1"
curl -sSfL --retry 3 -o sdk.zip "$url"
echo "$sum  sdk.zip" | sha256sum -c - >&2
7z x sdk.zip >&2
cd ASIOSDK
sdk=$(pwd -W 2>/dev/null || pwd)
test -f "$sdk/common/asio.h"
echo "CPAL_ASIO_DIR=$sdk"
# SDK 2.3.5 includes its headers from its root, which asio-sys 0.4 leaves out.
echo "CXXFLAGS_x86_64_pc_windows_msvc=-I$sdk"
# The runner's Clang can be older than its Visual Studio headers accept.
echo "BINDGEN_EXTRA_CLANG_ARGS=-I$sdk -D_ALLOW_COMPILER_AND_STL_VERSION_MISMATCH"
echo "LIBCLANG_PATH=C:/Program Files/LLVM/bin"
