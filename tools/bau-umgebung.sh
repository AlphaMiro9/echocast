#!/bin/bash
# Stellt die Entwicklerpakete ohne root bereit, für Rechner ohne «sudo apt install». Danach reicht: . tools/umgebung.sh
# Mit root ist das unnötig: sudo apt install libgstreamer1.0-dev libxkbcommon-dev
set -euo pipefail
cd "$(dirname "$0")/.."
ziel=$PWD/.sysroot
lib=usr/lib/x86_64-linux-gnu
mkdir -p "$ziel/debs" "$ziel/link"
(
    cd "$ziel/debs"
    apt-get download libgstreamer1.0-dev libglib2.0-dev libxkbcommon-dev libffi-dev libpcre2-dev libmount-dev \
        libblkid-dev libselinux1-dev libsepol-dev libunwind-dev libdw-dev libelf-dev zlib1g-dev
    for paket in *.deb; do dpkg-deb -x "$paket" ..; done
)
sed -i "s#=/usr#=$ziel/usr#" "$ziel/$lib"/pkgconfig/*.pc
# Gebunden wird gegen die Laufzeit-Bibliotheken, die auf dem Rechner schon da sind.
for name in xkbcommon gstreamer-1.0 glib-2.0 gobject-2.0 gio-2.0 gmodule-2.0; do
    ln -sf "$(ls /$lib/lib$name.so.* | head -1)" "$ziel/link/lib$name.so"
done
echo "Bereit: . tools/umgebung.sh"
