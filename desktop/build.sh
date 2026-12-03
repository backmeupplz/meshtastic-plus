#!/bin/bash
# Tests the desktop app and builds it for Linux and Windows (cross-compiled with mingw) into desktop/dist:
# meshplus-linux-x86_64.tar.gz and meshplus-windows-x86_64.exe. Runs on Ubuntu 22.04 (CI's ubuntu-22.04 runner), so the
# Linux build needs glibc 2.35 or newer. MESHPLUS_VERSION (e.g. 0.8.3) is the version the app shows; Cargo.toml's otherwise.
#   desktop/build.sh            installs the build packages and Rust first when missing (needs root or sudo)
set -euo pipefail
cd "$(dirname "$0")"
sudo=""; [ "$(id -u)" = 0 ] || sudo=sudo
need=()
for p in pkg-config libdbus-1-dev libudev-dev gcc-mingw-w64-x86-64; do dpkg -s "$p" > /dev/null 2>&1 || need+=("$p"); done
[ ${#need[@]} = 0 ] || { $sudo apt-get update -qq && $sudo env DEBIAN_FRONTEND=noninteractive apt-get install -y -qq "${need[@]}" > /dev/null; }
command -v cargo > /dev/null || [ -x "$HOME/.cargo/bin/cargo" ] ||
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y -q --profile minimal
export PATH="$HOME/.cargo/bin:$PATH"
rustup target add x86_64-pc-windows-gnu > /dev/null
cargo test --locked
cargo build --release --locked
cargo build --release --locked --target x86_64-pc-windows-gnu
rm -rf dist && mkdir dist
tar -czf dist/meshplus-linux-x86_64.tar.gz -C target/release meshplus
cp target/x86_64-pc-windows-gnu/release/meshplus.exe dist/meshplus-windows-x86_64.exe
ls -l dist
