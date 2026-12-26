#!/bin/sh
# Legt das gebaute Programm mit allem, was der Desktop braucht, unter $1 ab. Für Flatpak und AppImage.
set -eu
cd "$(dirname "$0")/.."
app=ch.swissecho.EchoCast
install -Dm755 target/release/echocast "$1/bin/echocast"
install -Dm644 paket/$app.desktop "$1/share/applications/$app.desktop"
install -Dm644 paket/$app.metainfo.xml "$1/share/metainfo/$app.metainfo.xml"
install -Dm644 res/$app.svg "$1/share/icons/hicolor/scalable/apps/$app.svg"
install -Dm644 LICENSE "$1/share/licenses/$app/LICENSE"
install -Dm644 paket/symbole/HERKUNFT "$1/share/licenses/$app/SYMBOLE"
# In hicolor sucht jeder Desktop zuletzt; eigene Symbole des Systems gehen also vor.
for bild in paket/symbole/*.svg; do
    install -Dm644 "$bild" "$1/share/icons/hicolor/scalable/actions/$(basename "$bild")"
done
