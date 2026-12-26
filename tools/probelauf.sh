#!/bin/bash
# Startet ein fertiges Paket ohne Bildschirm und schaut, ob es Ton hätte und auf Handys wartet: tools/probelauf.sh BEFEHL …
# Fehlt ein Baustein für den Ton, steht «Kein Ton» im Protokoll. Braucht weston.
set -uo pipefail
XDG_RUNTIME_DIR=$(mktemp -d)
export XDG_RUNTIME_DIR WAYLAND_DISPLAY=probe
weston --backend="${WESTON_BACKEND:-headless-backend.so}" --socket=probe --idle-time=0 >"$XDG_RUNTIME_DIR/weston.log" 2>&1 &
fenster=$!
for _ in {1..20}; do [ -S "$XDG_RUNTIME_DIR/probe" ] && break; sleep 0.5; done
"$@" >"$XDG_RUNTIME_DIR/app.log" 2>&1 &
app=$!
gut=1
for _ in {1..40}; do
    sleep 1
    if (exec 3<>/dev/tcp/127.0.0.1/8009) 2>/dev/null; then gut=0; break; fi
done
sleep 2
kill -0 $app 2>/dev/null || gut=1
grep -q "Kein Ton" "$XDG_RUNTIME_DIR/app.log" && gut=1
cat "$XDG_RUNTIME_DIR/app.log"
[ $gut = 0 ] && echo "Läuft und wartet auf Handys." || { echo "Läuft nicht."; cat "$XDG_RUNTIME_DIR/weston.log"; }
kill $app $fenster 2>/dev/null
exit $gut
