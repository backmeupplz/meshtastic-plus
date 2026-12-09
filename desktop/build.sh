#!/bin/bash
# Tests the desktop app and builds it for Linux and Windows (cross-compiled with mingw) into desktop/dist:
# meshplus-windows-x86_64.exe, and for Linux meshplus-x86_64.AppImage and meshplus-linux-x86_64.{deb,rpm,tar.gz}. Runs on Ubuntu 22.04 (CI's
# ubuntu-22.04 runner), so the Linux build needs glibc 2.35 or newer (Ubuntu 22.04, Debian 12, Fedora 36 and later). MESHPLUS_VERSION (e.g. 0.8.3) is the version the app shows; Cargo.toml's otherwise.
#   desktop/build.sh            installs the build packages and Rust first when missing (needs root or sudo)
#   desktop/build.sh --check    tests, then only type-checks the Windows build: no release builds (CI on PRs, minutes not
#                               twenty: the release profile's LTO with one codegen unit is a slow single-threaded link)
set -euo pipefail
umask 022 # CI runs with 000, and dpkg-deb refuses world-writable package dirs
cd "$(dirname "$0")"
sudo=""; [ "$(id -u)" = 0 ] || sudo=sudo
need=()
# The window libraries the app loads at runtime (winit and xkbcommon-dl dlopen them) that the AppImage carries itself,
# since a desktop may not have them (Ubuntu with only X11 has no libxkbcommon-x11, #1472). The AppImage excludelist
# (github.com/AppImageCommunity/pkg2appimage/blob/master/excludelist) leaves libGL, libEGL, libX11, libX11-xcb, libxcb
# and libwayland-client to the system, so they aren't here
appimage_debs="libxkbcommon0 libxkbcommon-x11-0 libxcb-xkb1 libxcursor1 libxrandr2 libxi6 libxrender1 libxfixes3 libxext6 libwayland-cursor0 libwayland-egl1"
appimage_libs="libxkbcommon.so.0 libxkbcommon-x11.so.0 libxcb-xkb.so.1 libXcursor.so.1 libXrandr.so.2 libXi.so.6 libXrender.so.1 libXfixes.so.3 libXext.so.6 libwayland-cursor.so.0 libwayland-egl.so.1"
for p in gcc pkg-config libdbus-1-dev libudev-dev gcc-mingw-w64-x86-64 rpm file curl patchelf $appimage_debs; do dpkg -s "$p" > /dev/null 2>&1 || need+=("$p"); done
[ ${#need[@]} = 0 ] || { $sudo apt-get update -qq && $sudo env DEBIAN_FRONTEND=noninteractive apt-get install -y -qq "${need[@]}" > /dev/null; }
command -v cargo > /dev/null || [ -x "$HOME/.cargo/bin/cargo" ] ||
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y -q --profile minimal
export PATH="$HOME/.cargo/bin:$PATH"
rustup target add x86_64-pc-windows-gnu > /dev/null
cargo test --locked
[ "${1:-}" = --check ] && { cargo check --locked --target x86_64-pc-windows-gnu; exit; }
cargo build --release --locked
cargo build --release --locked --target x86_64-pc-windows-gnu
version=${MESHPLUS_VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)}
rm -rf dist && mkdir -p dist/root/usr/bin dist/root/usr/share/applications dist/root/usr/share/icons/hicolor/256x256/apps
cp target/x86_64-pc-windows-gnu/release/meshplus.exe dist/meshplus-windows-x86_64.exe
tar -czf dist/meshplus-linux-x86_64.tar.gz -C target/release meshplus

# The installed layout every Linux package shares: the app, its menu entry and its icon.
install -m 755 target/release/meshplus dist/root/usr/bin/
install -m 644 meshplus.desktop dist/root/usr/share/applications/
install -m 644 icon.png dist/root/usr/share/icons/hicolor/256x256/apps/meshplus.png
summary="Message your friends over Meshtastic radios"
# Bluetooth needs BlueZ (bluetoothd), only recommended since USB and Wi-Fi work without it.
# the window and OpenGL libraries the app loads at runtime (X11 or Wayland), which the packages' automatic deps can't see
gui_debs="libgl1 libegl1 libx11-6 libx11-xcb1 libxcursor1 libxrandr2 libxi6 libxkbcommon0 libxkbcommon-x11-0 libwayland-client0 libwayland-cursor0 libwayland-egl1"
gui_rpms="libGL.so.1()(64bit) libEGL.so.1()(64bit) libX11.so.6()(64bit) libX11-xcb.so.1()(64bit) libXcursor.so.1()(64bit) libXrandr.so.2()(64bit) libXi.so.6()(64bit) libxkbcommon.so.0()(64bit) libxkbcommon-x11.so.0()(64bit) libwayland-client.so.0()(64bit) libwayland-cursor.so.0()(64bit) libwayland-egl.so.1()(64bit)"
about="Mesh+ is a friendly chat app for Meshtastic LoRa radios. Connect a radio over USB, Bluetooth or Wi-Fi and message friends with no cell signal or internet."

# .deb (Debian, Ubuntu, Mint, Pop!_OS)
cp -a dist/root dist/deb && mkdir dist/deb/DEBIAN
cat > dist/deb/DEBIAN/control <<CONTROL
Package: meshplus
Version: $version
Architecture: amd64
Maintainer: Mesh+ <support@borodutch.com>
Depends: libc6 (>= 2.35), libgcc-s1, libdbus-1-3, libudev1, $(echo $gui_debs | sed "s/ /, /g")
Recommends: bluez
Section: net
Priority: optional
Homepage: https://meshplus.app
Description: $summary
 $about
CONTROL
dpkg-deb --root-owner-group -Zxz --build dist/deb dist/meshplus-linux-x86_64.deb > /dev/null

# .rpm (Fedora, openSUSE, RHEL); rpmbuild adds the library requirements it finds in the binary
mkdir -p dist/rpm
cat > dist/rpm/meshplus.spec <<SPEC
%define debug_package %{nil}
%global __os_install_post %{nil}
Name: meshplus
Version: $version
Release: 1
Summary: $summary
License: MIT
URL: https://meshplus.app
Requires: $gui_rpms
Recommends: bluez
%description
$about
%install
cp -a $PWD/dist/root/. %{buildroot}/
%files
/usr/bin/meshplus
/usr/share/applications/meshplus.desktop
/usr/share/icons/hicolor/256x256/apps/meshplus.png
SPEC
rpmbuild -bb --quiet --define "_topdir $PWD/dist/rpm" --define "_rpmdir $PWD/dist/rpm" dist/rpm/meshplus.spec
mv dist/rpm/x86_64/*.rpm dist/meshplus-linux-x86_64.rpm

# .AppImage (any distro: download, make executable, run)
tool=target/appimagetool-1.9.1
# the AppImage magic bytes in its ELF header are zeroed, or emulators (Docker on an ARM Mac) refuse to run it
[ -x "$tool" ] || { curl -fsSL -o "$tool" https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage &&
  printf '\0\0\0' | dd of="$tool" bs=1 seek=8 conv=notrunc 2> /dev/null && chmod +x "$tool"; }
cp -a dist/root dist/AppDir
cp meshplus.desktop dist/AppDir/ && cp icon.png dist/AppDir/meshplus.png && ln -s meshplus.png dist/AppDir/.DirIcon
ln -s usr/bin/meshplus dist/AppDir/AppRun
# The app finds the bundled libraries through its RUNPATH and they find each other through theirs ($ORIGIN), not through
# LD_LIBRARY_PATH, which would leak them into the browser the app opens links in
mkdir dist/AppDir/usr/lib
for l in $appimage_libs; do cp -L "/usr/lib/x86_64-linux-gnu/$l" dist/AppDir/usr/lib/; done
patchelf --set-rpath '$ORIGIN' dist/AppDir/usr/lib/*
patchelf --set-rpath '$ORIGIN/../lib' dist/AppDir/usr/bin/meshplus
ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 VERSION=$version "$tool" -n dist/AppDir dist/meshplus-x86_64.AppImage 2>&1 | tail -3

rm -rf dist/root dist/deb dist/rpm dist/AppDir
ls -l dist
