#!/bin/bash
# The .deb, from what `cargo build --release --workspace` left in target/release, and the
# `latest.json` that installed copies look at. Usage: linux/package.sh <folder for both>
set -euo pipefail
cd "$(dirname "$0")/.."
out=$(realpath -m "${1:?the folder for the package}")
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
name="mindfultech-slack_${version}_amd64.deb"
icons=../desktop/src-tauri/icons

root=$(mktemp -d)
chmod 755 "$root"
trap 'rm -r "$root"' EXIT
install -Dm755 target/release/mindfultech-slack-windows "$root/usr/lib/mindfultech-slack/mindfultech-slack"
install -Dm755 target/release/mindfultech-slack-web "$root/usr/lib/mindfultech-slack/mindfultech-slack-web"
install -d "$root/usr/bin" "$root/DEBIAN"
ln -s ../lib/mindfultech-slack/mindfultech-slack "$root/usr/bin/mindfultech-slack"
install -Dm644 linux/ec.mindfultech.slack.native.desktop -t "$root/usr/share/applications"
for size in 32 128 256 512; do
  case $size in 256) file=128x128@2x.png ;; 512) file=icon.png ;; *) file=${size}x${size}.png ;; esac
  install -Dm644 "$icons/$file" "$root/usr/share/icons/hicolor/${size}x${size}/apps/mindfultech-slack.png"
done

# The libraries they are linked to, as this system calls their packages.
shlibs=$(mktemp -d)
mkdir "$shlibs/debian" && touch "$shlibs/debian/control"
libraries=$(cd "$shlibs" && dpkg-shlibdeps -O --ignore-missing-info "$root"/usr/lib/mindfultech-slack/* |
  sed -n 's/^shlibs:Depends=//p')
rm -r "$shlibs"

# Of GStreamer, `bad` has what WebKit needs for Opus and AV1, which are most of the web's videos.
cat > "$root/DEBIAN/control" <<CONTROL
Package: mindfultech-slack
Version: $version
Architecture: amd64
Maintainer: MindfulTech <crpozo@users.noreply.github.com>
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Depends: $libraries, libwayland-client0, libvulkan1, libegl1, gstreamer1.0-plugins-base, gstreamer1.0-plugins-good, gstreamer1.0-plugins-bad, gstreamer1.0-libav, glib-networking, fonts-ubuntu, xdg-utils
Recommends: google-chrome-stable | chromium | chromium-browser | microsoft-edge-stable | brave-browser, gnome-keyring | org.freedesktop.secrets, mesa-vulkan-drivers, fonts-noto-color-emoji, fonts-noto-core, xwayland, pkexec
Section: net
Priority: optional
Homepage: https://slack.mindfultech.ec
Description: MindfulTech Slack, native
 Channels, direct messages, threads, files, voice messages and calls; boards,
 the calendar, the Vault, notes, news, music, sales and skills. With no browser
 inside: only a call, a video or a PDF open one, while they are seen.
CONTROL

mkdir -p "$out"
dpkg-deb --root-owner-group -Zxz --build "$root" "$out/$name" > /dev/null
sha256=$(sha256sum "$out/$name" | cut -d' ' -f1)
printf '{"version":"%s","file":"%s","sha256":"%s"}\n' "$version" "$name" "$sha256" > "$out/latest.json"
echo "$out/$name"
