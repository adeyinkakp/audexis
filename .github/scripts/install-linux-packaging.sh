#!/usr/bin/env bash
set -euo pipefail
sudo apt-get update
sudo apt-get install -y clang cmake pkg-config libasound2-dev libdbus-1-dev \
  libfontconfig1-dev libxkbcommon-dev libx11-dev libxi-dev libxcursor-dev \
  libxrandr-dev libgl1-mesa-dev libwayland-dev dpkg-dev rpm libarchive-tools desktop-file-utils
cargo install cargo-deb --version 3.8.0 --locked
cargo install cargo-generate-rpm --version 0.21.1 --locked
