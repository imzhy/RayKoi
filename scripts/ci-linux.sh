#!/usr/bin/env bash
# Run inside Ubuntu 20.04 with the host's pinned Rust toolchain mounted read-only.
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive LC_ALL=C.UTF-8
export PATH="/opt/rust/bin:$PATH" LD_LIBRARY_PATH=/opt/rust/lib
apt-get -o Acquire::Retries=3 update
apt-get -o Acquire::Retries=3 install -y --no-install-recommends \
    build-essential ca-certificates pkg-config cmake binutils python3 \
    libfontconfig1-dev libwayland-dev libxkbcommon-x11-dev libx11-xcb-dev \
    libssl-dev libzstd-dev libglib2.0-dev libvulkan1 libegl1-mesa \
    libgl1-mesa-dri libgl1-mesa-glx mesa-vulkan-drivers libllvm12

cargo fetch --locked --target x86_64-unknown-linux-gnu
bash scripts/build-linux.sh --jobs 3
python3 scripts/package.py linux target/linux/raykoi
bash tests/linux-package.sh --smoke "dist/RayKoi-$VERSION-linux-x64.tar.gz"
