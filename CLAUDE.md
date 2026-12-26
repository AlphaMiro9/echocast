# EchoCast

Macht einen Linux-Laptop im WLAN zum Chromecast-artigen Lautsprecher für SwissEcho. Geschwister-Projekt von SwissEcho, mit denselben Werten: einfach schlägt vollständig, keine unnötigen Einstellungen, kein Tracking. `README.md` ist die Produktseite ohne Technik, alles Technische steht hier.

## Regeln

- Deutsch in Schweizer Rechtschreibung («ss»), Du-Form, keine Fachwörter in der Oberfläche. Neue Texte immer in allen fünf Sprachen (`texts.rs`).
- Kommentare und Commits auf Deutsch; Kommentare erklären, warum.
- `crates/core` kennt weder Fenster noch Linux-Dienste, damit Windows später möglich bleibt.
- Die Firewall ändert nur der Nutzer über den Knopf. Der Helfer `paket/freigabe` läuft als root: Er nimmt nur private Netze an und darf nie mehr können.
- Vom Handy kommt nichts Vertrauenswürdiges: nur `http(s)`-Adressen abspielen (GStreamer öffnet sonst auch Dateien und das Mikrofon), Grössen begrenzen.
- Kein Ziel: Apps mit Googles Cast-Bibliothek. Sie verlangen ein von Google signiertes Gerät.

## Aufbau

| Teil | Aufgabe |
| --- | --- |
| `core/envelope.rs` | Hülle der Nachrichten: Länge und Protobuf |
| `core/cast.rs` | Das Gespräch (CASTV2) als Empfänger, reine Logik ohne Netz und Ton |
| `core/sound.rs` | GStreamer in eigenem Faden, verbindet nach Aussetzern neu |
| `core/server.rs` | TLS auf Port 8009, verbindet Gespräch und Ton, meldet den Stand als `View` |
| `app/window.rs` | Fenster mit libcosmic |
| `app/avahi.rs` | Anzeige im WLAN |
| `app/mpris.rs` | Medientasten, Wachhalten beim Spielen |
| `app/network.rs` | Heimnetz finden, Firewall freigeben |
| `app/device.rs` | Kennung und Zertifikat in `~/.local/share/echocast` |

Jeder Auftrag an den Ton trägt eine Nummer (`epoch`). Was der Ton zu einem älteren Auftrag meldet, zählt nicht: So bringt ein Senderwechsel nichts durcheinander.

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

Das Paket liegt danach in `dist/`. `ECHOCAST_PORT=8010 cargo run -p echocast` läuft neben einem anderen Empfänger, `cargo run -p echocast-core --example dienst -- 8010` ganz ohne Fenster.

libcosmic ist auf einen Commit festgelegt, weil es noch keine stabile Schnittstelle hat. Es nutzt zbus 6; `crates/app` muss dieselbe Hauptversion nehmen.

## Offen

- Rätoromanische Texte sollte jemand mit Muttersprache gegenlesen.
- Tippt man die Regel in ufw von Hand weg, merkt EchoCast das nicht: Es liest nur den eigenen Vermerk in `/var/lib/echocast`.
