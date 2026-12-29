#!/usr/bin/env bash
# Linux -> Windows x64. Build one GPU/WARP executable for both package formats.
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER="${CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER:-x86_64-w64-mingw32-gcc}"
export GPUI_SHADERS_DIR="${GPUI_SHADERS_DIR:-$PWD/.runtime/shaders}"
exec python3 scripts/build-windows.py "$@"
