#!/bin/bash
# Baut dist/EchoCast-<Version>-x86_64.AppImage. Gedacht für Ubuntu 24.04: Auf deutlich älteren Systemen läuft es nicht,
# aber das GStreamer aus Debian 12 bricht bei vielen HLS-Sendern ab.
# $APPIMAGETOOL und $APPIMAGE_RUNTIME zeigen auf die beiden Dateien vom AppImage-Projekt.
set -euo pipefail
umask 022
cd "$(dirname "$0")/.."
cargo build --release --locked -p echocast

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
app=ch.swissecho.EchoCast
system=/usr/lib/x86_64-linux-gnu
bau=$(mktemp -d)
trap 'rm -rf "$bau"' EXIT
wurzel=$bau/AppDir
lib=$wurzel/usr/lib
tools/einrichten.sh "$wurzel/usr"

# Nur, was Radio und Podcasts brauchen: holen, auspacken, abspielen.
# Manche HLS-Sender schicken ein Bild mit. Ohne openh264 und videoparsersbad käme dort auch kein Ton.
mkdir -p "$lib/gstreamer-1.0" "$lib/gio/modules"
for teil in adaptivedemux2 aes apetag audioconvert audiofx audioparsers audioresample coreelements faad flac gio hls icydemux \
    id3demux isomp4 matroska mpegtsdemux mpg123 ogg openh264 opus opusparse playback pulseaudio soup typefindfunctions videoparsersbad volume vorbis wavparse; do
    cp "$system/gstreamer-1.0/libgst$teil.so" "$lib/gstreamer-1.0/"
done
cp "$system/gstreamer1.0/gstreamer-1.0/gst-plugin-scanner" "$lib/gstreamer-1.0/"
# Für verschlüsselte Adressen (https).
cp "$system/gio/modules/libgiognutls.so" "$lib/gio/modules/"

# Diese hier lädt GStreamer erst beim Start nach; ldd sieht sie nicht.
cp -L "$system/libsoup-3.0.so.0" "$lib/"

# Was zum System gehört, muss von dort kommen: C-Bibliothek, Grafik, Fenster.
fremd='^(ld-linux.*|lib(c|m|dl|rt|pthread|resolv|util|gcc_s|stdc\+\+|EGL|GL|GLX|GLdispatch|gbm|drm|wayland-.*|X.*|x.*|expat|fontconfig|freetype|asound|z|com_err))\.so'
export LD_LIBRARY_PATH=$system/pulseaudio
find "$wurzel" -type f \( -name '*.so*' -o -name echocast -o -name gst-plugin-scanner \) -print0 | xargs -0 ldd |
    awk '/not found/ { print "fehlt:", $1 > "/dev/stderr"; schlecht = 1 } $3 ~ /^\// { print $3 } END { exit schlecht }' | sort -u |
    while read -r datei; do
        [[ $(basename "$datei") =~ $fremd ]] || cp -Lu "$datei" "$lib/"
    done
unset LD_LIBRARY_PATH

# Die Lizenzen der mitgelieferten Bibliotheken.
for datei in "$lib"/*.so* "$lib"/gstreamer-1.0/*.so; do
    dpkg -S "*/$(basename "$datei")" 2>/dev/null | cut -d: -f1
done | sort -u | while read -r name; do
    [ -f "/usr/share/doc/$name/copyright" ] && install -Dm644 "/usr/share/doc/$name/copyright" "$wurzel/usr/share/doc/$name/copyright"
done

cat >"$wurzel/AppRun" <<'X'
#!/bin/sh
hier=$(dirname "$(readlink -f "$0")")
export LD_LIBRARY_PATH="$hier/usr/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export XDG_DATA_DIRS="${XDG_DATA_DIRS:-/usr/local/share:/usr/share}:$hier/usr/share"
export GIO_MODULE_DIR="$hier/usr/lib/gio/modules"
export GST_PLUGIN_SYSTEM_PATH_1_0="$hier/usr/lib/gstreamer-1.0"
export GST_PLUGIN_SCANNER_1_0="$hier/usr/lib/gstreamer-1.0/gst-plugin-scanner"
# Ein eigenes Verzeichnis der Bausteine, sonst brächte es das des Systems durcheinander.
export GST_REGISTRY_1_0="${XDG_CACHE_HOME:-$HOME/.cache}/echocast/bausteine.bin"
exec "$hier/usr/bin/echocast" "$@"
X
chmod 755 "$wurzel/AppRun"
ln -s "usr/share/applications/$app.desktop" "$wurzel/$app.desktop"
ln -s "usr/share/icons/hicolor/scalable/apps/$app.svg" "$wurzel/$app.svg"
ln -s $app.svg "$wurzel/.DirIcon"
mkdir -p dist
ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$APPIMAGETOOL" --no-appstream --runtime-file "$APPIMAGE_RUNTIME" "$wurzel" "dist/EchoCast-$version-x86_64.AppImage"
