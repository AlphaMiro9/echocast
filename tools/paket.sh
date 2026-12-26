#!/bin/bash
# Baut dist/echocast_<Version>_amd64.deb. Braucht dpkg-dev; root braucht es nicht.
set -euo pipefail
umask 022
cd "$(dirname "$0")/.."
. tools/umgebung.sh
cargo build --release --locked -p echocast

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
art=$(dpkg --print-architecture)
app=ch.swissecho.EchoCast
bau=$(mktemp -d)
trap 'rm -rf "$bau"' EXIT
wurzel=$bau/debian/echocast

install -Dm755 target/release/echocast "$wurzel/usr/bin/echocast"
install -Dm755 paket/freigabe "$wurzel/usr/lib/echocast/freigabe"
install -Dm644 paket/$app.policy "$wurzel/usr/share/polkit-1/actions/$app.policy"
install -Dm644 paket/$app.desktop "$wurzel/usr/share/applications/$app.desktop"
install -Dm644 paket/$app.metainfo.xml "$wurzel/usr/share/metainfo/$app.metainfo.xml"
install -Dm644 res/$app.svg "$wurzel/usr/share/icons/hicolor/scalable/apps/$app.svg"
install -Dm644 paket/copyright "$wurzel/usr/share/doc/echocast/copyright"
printf 'echocast (%s) noble; urgency=medium\n\n  * Siehe Versionsgeschichte im Git-Repo.\n\n -- SwissEcho <swissecho@localhost>  %s\n' \
    "$version" "$(git log -1 --format=%cD 2>/dev/null || date -R)" | gzip -9n >"$wurzel/usr/share/doc/echocast/changelog.gz"

# Welche Bibliotheken nötig sind, liest dpkg-shlibdeps aus dem Programm; was erst beim Start geladen wird, steht hier.
printf 'Source: echocast\n\nPackage: echocast\nArchitecture: any\n' >"$bau/debian/control"
libs=$(cd "$bau" && dpkg-shlibdeps -O debian/echocast/usr/bin/echocast 2>/dev/null | sed -n 's/^shlibs:Depends=//p')
mkdir "$wurzel/DEBIAN"
cat >"$wurzel/DEBIAN/control" <<X
Package: echocast
Version: $version
Architecture: $art
Maintainer: SwissEcho <swissecho@localhost>
Installed-Size: $(du -sk "$wurzel/usr" | cut -f1)
Depends: $libs, libwayland-client0, libegl1, gstreamer1.0-plugins-base, gstreamer1.0-plugins-good, gstreamer1.0-plugins-bad, avahi-daemon
Recommends: pkexec, ufw, bluez, libspa-0.2-bluetooth, pipewire-pulse, mesa-vulkan-drivers
Section: sound
Priority: optional
Homepage: https://github.com/AlphaMiro9/echocast
Description: Macht den Laptop zum Lautsprecher fürs Handy
 EchoCast erscheint im WLAN als Chromecast für Radio und Podcasts und zeigt an,
 was das Handy über Bluetooth auf dem Laptop spielt.
X
install -m755 paket/prerm "$wurzel/DEBIAN/prerm"
(cd "$wurzel" && find usr -type f -print0 | sort -z | xargs -0 md5sum >DEBIAN/md5sums)
mkdir -p dist
dpkg-deb --root-owner-group --build "$wurzel" "dist/echocast_${version}_$art.deb"
