# Datenschutzerklärung EchoCast

Stand: 26. Dezember 2026. Fragen dazu beantworten wir über die [Issues auf GitHub](https://github.com/AlphaMiro9/echocast/issues).

## Kurz gesagt

EchoCast hat kein Benutzerkonto, keine Werbung, keine Statistik und kein Tracking. Es gibt keinen Server von EchoCast, an den Daten über dich gehen.

## Was auf deinem Laptop bleibt

Im Ordner `~/.local/share/echocast` liegen die fünf zuletzt gehörten Sender, der Name, den du dem Laptop gibst, und eine zufällige Kennung mit Zertifikat, damit dein Handy ihn wiedererkennt. Beim Flatpak und AppImage merkt sich EchoCast dort auch, in welchem Heimnetz dein Handy schon durchkam. Einzelne Sender entfernst du im Fenster mit dem Kreuz. Podcasts und Musik über Bluetooth merkt sich EchoCast nicht.

## Mit wem sich EchoCast verbindet

Wie bei jeder Internetverbindung sieht die Gegenseite deine IP-Adresse und den Namen der App. Mehr sendet EchoCast nicht mit.

| Wozu | Gegenseite |
| --- | --- |
| Radio und Podcasts | Server des Senders oder Podcasts, den dein Handy wählt |
| Titelbild | Adresse, die dein Handy dazu nennt |

## Was andere in deinem Netz sehen

- **WLAN:** Solange EchoCast offen ist, zeigt es seinen Namen und seine Kennung allen Geräten im gleichen Netz. Sie können etwas abspielen und sehen, was läuft, wie bei einem Chromecast.
- **Bluetooth:** Nur wenn du auf «Über Bluetooth koppeln» klickst, ist der Laptop für neue Geräte sichtbar, höchstens drei Minuten. Ohne dein Ja koppelt sich niemand.
- **Firewall:** EchoCast öffnet sie nur auf deinen Klick und nur für dein Heimnetz.

## Löschen

Entferne EchoCast, damit verschwindet auch die Regel in der Firewall. Lösche danach den Ordner `~/.local/share/echocast`, beim Flatpak `~/.var/app/ch.swissecho.EchoCast`. Eine Regel, die du mit dem kopierten Befehl selbst angelegt hast, entfernst du mit demselben Befehl und `delete` nach `ufw`.
