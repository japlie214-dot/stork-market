#!/bin/sh
# What Ubuntu needs to build and run Stork Market. Rust and uv come on top.
set -eu
sudo=''; [ "$(id -u)" = 0 ] || sudo=sudo
$sudo apt-get update -qq
# cc and pkg-config build; the libraries are loaded when the window opens;
# the fonts are the ones crates/ui/src/kit/fonts.rs looks for first;
# secret-tool keeps passwords in the desktop's keyring; the portal draws
# the file dialogs, zenity where there is no portal.
$sudo apt-get install -y -qq --no-install-recommends \
  build-essential pkg-config \
  libx11-6 libx11-xcb1 libxcursor1 libxi6 libxrandr2 libxkbcommon0 libxkbcommon-x11-0 \
  libwayland-client0 libwayland-cursor0 libwayland-egl1 libegl1 libgl1 libgl1-mesa-dri \
  fonts-noto-core fonts-noto-cjk fonts-noto-mono fonts-dejavu-core \
  libsecret-tools xdg-utils xdg-desktop-portal zenity
