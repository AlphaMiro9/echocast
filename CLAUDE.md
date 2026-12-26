# EchoCast

Macht einen Linux-Laptop im WLAN zum Chromecast-artigen Lautsprecher und zeigt an, was das Handy über Bluetooth spielt. Geschwister-Projekt von SwissEcho, mit denselben Werten: einfach schlägt vollständig, keine unnötigen Einstellungen, kein Tracking. `README.md` ist die Produktseite ohne Technik, der Datenschutz steht in `DATENSCHUTZ.md`, alles Technische hier.

## Regeln

- Deutsch in Schweizer Rechtschreibung («ss»), Du-Form, keine Fachwörter in der Oberfläche. Neue Texte immer in allen fünf Sprachen (`texts.rs`).
- Kommentare und Commits auf Deutsch; Kommentare erklären, warum.
- `crates/core` kennt weder Fenster noch Linux-Dienste, damit Windows später möglich bleibt.
- Die Firewall ändert nur der Nutzer über den Knopf. Der Helfer `paket/freigabe` läuft als root: Er nimmt nur private Netze an und darf nie mehr können.
- Vom Handy kommt nichts Vertrauenswürdiges: nur `http(s)`-Adressen abspielen (GStreamer öffnet sonst auch Dateien und das Mikrofon), Grössen begrenzen.
- Kein Ziel: Apps mit Googles Cast-Bibliothek. Sie verlangen ein von Google signiertes Gerät; für sie gibt es Bluetooth.
- Bluetooth wird nur auf Knopfdruck eingeschaltet und sichtbar. Ein neues Handy bekommt nur Ton und Fernbedienung, und nur nach dem Ja des Nutzers.
- Das Repo ist öffentlich: nichts Privates und keine Schlüssel hineinlegen. Eine neue Gegenstelle kommt in `DATENSCHUTZ.md`, bevor sie ausgeliefert wird.

## Aufbau

| Teil | Aufgabe |
| --- | --- |
| `core/envelope.rs` | Hülle der Nachrichten: Länge und Protobuf |
| `core/cast.rs` | Das Gespräch (CASTV2) als Empfänger, reine Logik ohne Netz und Ton |
| `core/sound.rs` | GStreamer in eigenem Faden, verbindet nach Aussetzern neu |
| `core/server.rs` | TLS auf Port 8009, verbindet Gespräch und Ton, meldet den Stand als `View` |
| `app/window.rs` | Fenster mit libcosmic |
| `app/avahi.rs` | Anzeige im WLAN |
| `app/bluetooth.rs` | Handy koppeln, Titel und Knöpfe über BlueZ; den Ton spielt PipeWire |
| `app/mpris.rs` | Medientasten, Wachhalten beim Spielen |
| `app/network.rs` | Heimnetz finden, Firewall freigeben |
| `app/device.rs` | Kennung, Zertifikat, Name und letzte Sender in `~/.local/share/echocast` |

Jeder Auftrag an den Ton trägt eine Nummer (`epoch`). Was der Ton zu einem älteren Auftrag meldet, zählt nicht: So bringt ein Senderwechsel nichts durcheinander.

Alles, was spielt, ist eine Warteschlange, auch eine einzelne Sendung. `mediaSessionId` bleibt für die ganze Schlange gleich. Der Schlaftimer blendet über ein eigenes Element aus, damit der Lautstärkeregler stehen bleibt. Was zuletzt startet, spielt allein: Bluetooth und Cast halten sich gegenseitig an.

## Bauen und prüfen

```bash
sudo apt install libgstreamer1.0-dev libxkbcommon-dev
```

Ohne root legt `tools/bau-umgebung.sh` dieselben Pakete nach `.sysroot`; danach in jeder Shell `. tools/umgebung.sh`.

```bash
cargo test --workspace
```

```bash
cargo clippy --workspace --all-targets
```

```bash
tools/paket.sh
```

Das Paket liegt danach in `dist/`. Flatpak (`paket/ch.swissecho.EchoCast.yml`) und AppImage (`tools/appimage.sh`, in Ubuntu 24.04) baut GitHub. Beiden fehlt der Helfer für die Firewall, darum zeigt das Fenster dort den Befehl. Das Flatpak darf Bluetooth nicht entsperren: Dafür bräuchte es Zugriff auf alle Geräte.

 `ECHOCAST_PORT=8010 cargo run -p echocast` läuft neben einem anderen Empfänger, `cargo run -p echocast-core --example dienst -- 8010` ganz ohne Fenster.

## Veröffentlichen

`.github/workflows/ci.yml` prüft jeden Stand. Eine Marke wie `v0.2.0` baut alle drei Pakete, startet sie probeweise und legt sie als Release ab (`release.yml`); `gh workflow run release.yml` baut nur zur Probe. Bausteine von anderen haben eine feste Prüfsumme; die Version steht in `Cargo.toml` und muss dazu passen, ebenso der Eintrag in `metainfo.xml`. Bilder in `res/fenster.png`.

libcosmic ist auf einen Commit festgelegt, weil es noch keine stabile Schnittstelle hat. Es nutzt zbus 6; `crates/app` muss dieselbe Hauptversion nehmen.

## Offen

- Bluetooth ist gegen einen nachgebauten BlueZ geprüft, noch nicht mit einem echten Handy.
- SwissEcho schickt noch keine Warteschlange; «Weiter» und «Zurück» erscheinen erst, wenn eine App das tut.
- Rätoromanische Texte sollte jemand mit Muttersprache gegenlesen.
- Tippt man die Regel in ufw von Hand weg, merkt EchoCast das nicht: Es liest nur den eigenen Vermerk in `/var/lib/echocast`.
