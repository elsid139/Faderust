<p align="center"><a href="README.md">English</a> · <b>Deutsch</b></p>

<p align="center"><img src="assets/logo.svg" width="112" alt="Faderust logo"></p>

<h1 align="center">Faderust</h1>

<p align="center">
  <a href="https://github.com/Niklas970/faderust/releases/latest"><img src="https://img.shields.io/github/v/release/Niklas970/faderust?label=Download" alt="Neueste Version"></a>
  <a href="https://github.com/Niklas970/faderust/actions/workflows/ci.yml"><img src="https://github.com/Niklas970/faderust/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/Niklas970/faderust" alt="Lizenz MIT"></a>
  <img src="https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-0078d4" alt="Windows 10 | 11">
  <img src="https://img.shields.io/badge/status-alpha-e2793f" alt="Alpha">
  <a href="https://github.com/Niklas970/faderust/stargazers"><img src="https://img.shields.io/github/stars/Niklas970/faderust?style=flat" alt="Stars"></a>
  <img src="https://img.shields.io/badge/Rust-stable-dea584?logo=rust&logoColor=white" alt="Rust">
</p>

<p align="center">
  Audio-Mixer für Windows, als schlanker, offener Ersatz für Voicemeeter.<br>
  Jeder Ausgang bekommt seine eigene Mischung, Geräte dürfen im Betrieb kommen und gehen, virtuelle Kabel bringt Faderust selbst mit.
</p>

<p align="center"><b><a href="https://github.com/Niklas970/faderust/releases/latest">⬇ Download für Windows</a></b> · <a href="https://faderust.schmidhome.eu/">Website</a> · <a href="#installation">Installation</a></p>

![Faderust im Pult mit Geräten, Programmen und drei Ausgängen](assets/screenshot.png)

> **Alpha.** Faderust läuft, ist aber noch kaum auf echter Hardware erprobt. Fehler bitte als [Issue](https://github.com/Niklas970/faderust/issues) melden.

## Warum Faderust

| | Faderust | Voicemeeter | EarTrumpet |
|---|---|---|---|
| Open Source | MIT | nein | MIT |
| Eigene Mischung pro Ausgang | ja | ja | nein |
| Programme ohne Kabel pro Programm aufnehmen | ja | eingeschränkt | nein (nur Lautstärke) |
| Virtuelle Kabel | eingebaut, kein eigener Kernel-Treiber | eigener Treiber | nein |
| Rauschfilter, EQ, Gate, Ducking | ja | teilweise | nein |
| Stream-Deck-Plugin | ja | über Drittanbieter | nein |

## Was Faderust kann

- **Pult wie bei Voicemeeter.** Jedes Gerät und jedes Programm bekommt einen Streifen mit Fader, MUTE und den Knöpfen A1, A2, A3 für die Ausgänge. Jeder Ausgang hat einen eigenen Master-Fader.
- **Matrix für Feinarbeit.** Alternativ als Tabelle: jeder Eingang auf jedem Ausgang einzeln geregelt, z. B. das Mikro leiser auf dem Kopfhörer als im Stream.
- **Programme direkt aufnehmen.** Discord, Spotify oder der Browser bekommen einen eigenen Streifen mit Effekten, ganz ohne virtuelles Kabel pro Programm. Stille Programme blendet Faderust aus und holt sie auf Wunsch einzeln zurück („N still, zeigen“).
- **Eigene virtuelle Kabel, kein Zusatz-Treiber.** Das „Faderust Kabel“ (bis zu vier) richtet die App selbst ein, zum Beispiel eines für das Mikrofon und eines für Programme. Details unter [Faderust Kabel](#faderust-kabel).
- **Aufgeräumt.** Ausgänge lassen sich mit dem × ausblenden und kommen von selbst zurück, sobald wieder Ton auf ihnen spielt.
- **Geräte kommen und gehen.** Bluetooth-Kopfhörer aus- und wieder einschalten, USB-Gerät abziehen: Faderust verbindet neu, ohne die anderen Geräte zu unterbrechen.
- **Multipoint-freundlich.** Bluetooth-Ausgänge gibt Faderust bei Stille frei (nach 30 s, pro Ausgang einstellbar), damit die Kopfhörer zum Handy wechseln können. Kommt wieder Ton, öffnen sie sich von selbst.
- **Effekte pro Eingang:** Rauschunterdrückung ([RNNoise](https://jmvalin.ca/demo/rnnoise/), gegen Tastatur und Lüfter), Low-Cut, Drei-Band-EQ und Gate. Die Rauschunterdrückung läuft bei Geräten mit 48 kHz und verzögert den Ton um 10 ms.
- **Deutsch und Englisch.** Die Sprache folgt Windows und lässt sich unter „Design“ umstellen.
- **Einstellungen speichern sich selbst.** Der Geräte-Dialog übernimmt Änderungen kurz nach der letzten Eingabe.
- **Selbsttest.** Unter „Geräte“ prüft Faderust Geräte, Puffer, Rückkopplung, Fernsteuerung und Stream-Deck-Plugin und zeigt, was in Ordnung ist und was nicht. Der Bericht lässt sich für ein Issue kopieren.
- **Windows-Sound aus einer Hand:** Standardgeräte für Wiedergabe, Aufnahme und Anrufe sowie die Lautstärke pro Gerät.
- **Presets, Autostart im Tray, Updates in der App** (mit Signaturprüfung) und ein **Stream-Deck-Plugin**.
- **Kompakt und im Vordergrund.** Zwei Knöpfe in der Titelleiste: schmale Ansicht ohne Beschriftungen und „Immer im Vordergrund“, z. B. neben einem Spiel. Beides bleibt gespeichert.
- **Mini-Mixer im Tray (optional).** Unter „Design“ lässt sich einstellen, dass ein Klick aufs Tray-Symbol einen kleinen Mixer unten rechts über der Taskbar öffnet. Er schließt sich beim Klick daneben.
- **Lautstärke-Anzeige (optional).** Ändert das Stream Deck einen Pegel oder schaltet stumm, erscheint kurz unten am Bildschirm Name und neuer Wert. Die Anzeige nimmt keinen Fokus, lässt Klicks durch und ist unter „Design“ abschaltbar.
- **Echo und Soundboard.** Echo als Effekt pro Eingang (Slapback, Raum, Hall) und ein Soundboard, das WAV- und MP3-Dateien auf einem eigenen Streifen abspielt.
- **Design nach Geschmack.** Viele Designs (Dunkel, Hell, Carbon, Mitternacht, Sonnenuntergang, Terminal-Grün, Papier und mehr), Kappen-Stile, Pegel-Formen, Dichte sowie eigene Akzent- und Signalfarben. Die Vorschau im Design-Fenster zeigt jede Änderung sofort, ein Profil speichert das ganze Design unter einem Namen.
- **Meldungen als Karten.** Hinweise erscheinen oben rechts als kleine Karten, die von selbst verschwinden.
- **Design markieren für Rückmeldungen.** Unter „Geräte → Erweitert“ markierst du Bereiche in einem Screenshot des Fensters, schreibst Notizen und kopierst Bild und Liste in die Zwischenablage, um sie mit einem Wunsch zu schicken.

## Ansichten

<table>
  <tr>
    <td><img src="assets/matrix.png" alt="Matrix: jeder Eingang auf jedem Ausgang einzeln geregelt"><br><b>Matrix:</b> jeder Eingang auf jedem Ausgang einzeln, z. B. das Mikro leiser auf dem Kopfhörer als im Stream.</td>
  </tr>
  <tr>
    <td><img src="assets/design.png" alt="Design-Fenster mit Live-Vorschau, Designs und Profilen"><br><b>Design:</b> Live-Vorschau mit Beispielstreifen, Designs, Kappen, Dichte und Farben.</td>
  </tr>
</table>

## Designs

![Neun Designs: Dunkel, Hell, Carbon, GitHub-Dunkel, Mitternacht, Sonnenuntergang, Terminal-Grün, Neon-Pult und Papier](assets/designs.png)

Dunkel, Hell, Carbon, GitHub-Dunkel, Mitternacht, Sonnenuntergang, Terminal-Grün, Neon-Pult und Papier (Sepia, Tinte auf Papier): ein Klick unter „Design“ und alles ändert sich. Dazu kommen Kappen-Stile (Standard, Flach, Leuchtend, Pille, Neon, Hardware, Kachel), Pegel-Formen, Dichte, eigene Akzent- und Signalfarben und Profile, die das ganze Design speichern.

## Einstellungsfenster

<table>
  <tr>
    <td width="50%" valign="top"><img src="assets/dialog-presets.png" alt="Presets"><br><b>Presets</b><br>Fader, Stumm und Effekte aller Eingänge speichern und laden.</td>
    <td width="50%" valign="top"><img src="assets/dialog-windows.png" alt="Windows"><br><b>Windows</b><br>Standardgeräte und Lautstärken von Windows.</td>
  </tr>
</table>

<table>
  <tr>
    <td width="50%" valign="top"><img src="assets/dialog-devices.png" alt="Geräte"><br><b>Geräte</b><br>Eingänge, Ausgänge, Freigabezeit und Faderust Kabel.</td>
    <td width="50%" valign="top"><img src="assets/dialog-apps.png" alt="Programme"><br><b>Programme</b><br>Programme einem Kabel zuweisen und als Eingang hinzufügen.</td>
  </tr>
</table>

<table>
  <tr>
    <td width="50%" valign="top"><img src="assets/dialog-effects.png" alt="Effekte"><br><b>Effekte</b><br>Rauschfilter, Low-Cut, EQ, Gate und Ducking.</td>
  </tr>
</table>

## Installation

1. Unter [Releases](https://github.com/Niklas970/faderust/releases/latest) die Datei `Faderust_*_x64-setup.exe` laden und starten. Das Setup braucht keine Admin-Rechte und spricht Deutsch oder Englisch.
2. Das Setup ist nicht signiert, deshalb warnt Windows SmartScreen: „Weitere Informationen“ → „Trotzdem ausführen“.
3. Faderust aus dem Startmenü öffnen. Neue Versionen meldet die App oben in der Titelleiste, ein Klick auf die Versionsnummer sucht sofort danach.

Voraussetzung: Windows 10 (ab Version 2004) oder Windows 11.

## Erste Schritte

1. **Geräte** öffnen und Eingänge (Mikrofon, Line-In, Faderust Kabel) und Ausgänge (Kopfhörer, Lautsprecher, Stream) anlegen. Bluetooth braucht etwa 80 ms Puffer, USB meist 30 bis 60 ms.
2. Im **Pult** mit A1–A3 wählen, wohin ein Eingang spielt. Der Fader regelt alle eingeschalteten Ausgänge gemeinsam.
3. Fader bedienen: ziehen, Mausrad (mit Shift feiner), Doppelklick auf 0 dB, oder auf die dB-Zahl darunter klicken und einen Wert eintippen.
4. **Effekte** unter einem Streifen öffnet Low-Cut, EQ und Gate.
5. Unter **Design** zwischen Pult und Matrix wechseln, die Seite der Ausgänge und die Farben wählen.

### Programme

**+ Programm** im Pult zeigt alle Programme, die gerade Ton abspielen. **+ Eingang** nimmt eines direkt auf. Damit du es nicht doppelt hörst, stellt Faderust das Programm zuerst auf ein freies Faderust Kabel, das du nicht hörst (falls eingerichtet), und nimmt es dann auf. Ein Programm, das gerade still ist, blendet Faderust aus; **N still, zeigen** holt es zurück.

### Mikrofon für Discord, Teams & Co.

Unter **Geräte** legt **+ Programm-Mikro** einen Ausgang auf einem freien Faderust Kabel an, auf dem nur das Mikrofon mit seinen Effekten liegt. Im Programm wählst du die Aufnahme-Seite desselben Kabels als Mikrofon. Rückkopplungen (ein Ausgang spielt auf das Kabel, von dem ein Eingang kommt) schaltet Faderust stumm und zeigt „Schleife“.

### Faderust Kabel

Das Faderust Kabel ist ein virtuelles USB-Soundgerät (Stereo, 48 kHz, 24 Bit), das Faderust selbst bereitstellt. Faderust zeigt es als „Faderust Kabel (Wiedergabe)“ und „Faderust Kabel (Aufnahme)“; was ein Programm auf die Wiedergabe-Seite spielt, kommt auf der Aufnahme-Seite wieder heraus.

1. Unter **Geräte** → **Faderust Kabel** auf **Einrichten** klicken (einmalig, mit einer Administrator-Abfrage). Faderust lädt dabei [usbip-win2](https://github.com/vadimgrn/usbip-win2) herunter, prüft die Prüfsumme und installiert es im Hintergrund. In der Windows-App-Liste erscheint es nicht extra.
2. **Faderust Kabel** einschalten und die Anzahl wählen (1 bis 4), zum Beispiel eines für das Mikrofon und eines für Programme. Windows zeigt sie in seinen Einstellungen als „Faderust Cable“, „Faderust Cable 2“ und so weiter.
3. **Entfernen** nimmt die Einrichtung samt usbip-win2 wieder zurück.

Hinweis: Das Kabel ist noch ein Test und auf wenig Hardware erprobt.

### Ton von einem anderen Rechner

Faderust kann Ton von einem zweiten Rechner im Heimnetz (zum Beispiel ein Laptop mit Linux oder macOS) als Eingang annehmen. Es nutzt das offene Format [VBAN](https://vb-audio.com/Voicemeeter/vban.htm) (UDP-Ports 6980 und 6981). Der Ton ist verschlüsselt: Das Koppeln läuft über SPAKE2 mit dem Code, jedes Paket wird mit ChaCha20-Poly1305 versiegelt.

1. In Faderust **+ Eingang** → **Netzwerk (VBAN, UDP 6980)**. Beim ersten Mal fragt Windows nach der Freigabe für das Netzwerk.
2. Unter **Geräte** → **Verbindungen** → **Ton von anderem Rechner** auf **Koppeln starten** klicken. Zwei Minuten lang erscheint ein sechsstelliger Code.
3. Auf dem anderen Rechner `faderust-send` vom [neuesten Release](https://github.com/Niklas970/faderust/releases/latest) laden (`linux-x86_64` oder `macos-universal`), entpacken und mit `./faderust-send` starten. Es findet den Faderust-PC selbst, fragt einmal nach dem Code und sendet dann das Standard-Mikrofon. Unter macOS vorher die Download-Markierung entfernen (`xattr -d com.apple.quarantine faderust-send`) und das Mikrofon erlauben. Wird der PC nicht gefunden, probiert `--to <Adresse>` eine Adresse.
4. Beim nächsten Mal reicht `./faderust-send`. `--list` zeigt die Eingabegeräte, `--device <Teil des Namens>` wählt eines. **Entfernen** neben einem gekoppelten Gerät hebt die Kopplung auf.
5. Für den Ton des ganzen Rechners statt eines Mikrofons: unter Linux `PULSE_SOURCE` auf eine „Monitor“-Quelle setzen (`pactl list short sources`), unter macOS den Ton über ein Loopback-Gerät wie BlackHole leiten und das mit `--device` wählen.

Faderust spielt nur Ton, dessen Stream-Name ein Kopplungs-Token ist; andere VBAN-Sender können also mitsenden, wenn sie dieses Token als Stream-Namen verwenden. Auf echter Hardware noch nicht getestet.

## Datenschutz

Faderust arbeitet offline. Es sendet nichts über dich und hat kein Konto, keine Telemetrie und keine Werbung. Netzwerkverkehr gibt es nur, wenn du ihn startest oder erlaubst:

- Die Update-Suche fragt GitHub (`api.github.com`, `github.com`) nach der neuesten Version und lädt das Setup erst, wenn du auf Installieren klickst. Test-Builds werden nur geprüft, wenn du sie einschaltest.
- Die Einrichtung des Faderust Kabels lädt einmal usbip-win2 von GitHub und prüft die Prüfsumme.
- Die Stream-Deck-Verbindung ist lokal (`127.0.0.1`) und verlässt deinen Rechner nicht.

Einstellungen, Presets und das Protokoll bleiben in `%APPDATA%\Faderust`. Wenn du ein Problem meldest, entscheidest du, was du ins Issue kopierst.

## Grenzen

- Programme merken sich Fader, Ausgänge und Effekte, solange ihr Streifen im Pult bleibt: Startet Discord neu, kommt es mit seinen alten Einstellungen zurück. Entfernst du den Streifen unter „Geräte“, sind sie weg.
- Kein eigener Kernel-Treiber. Die virtuellen Kabel („Faderust Kabel“, bis zu vier) sind USB-Soundgeräte, die Faderust selbst per USB/IP bereitstellt. Windows bindet dafür seinen eingebauten USB-Audiotreiber; der USB/IP-Teil ist [usbip-win2](https://github.com/vadimgrn/usbip-win2) (BSD-2, von Microsoft signiert), das die Einrichtung einmalig installiert.
- Windows liefert den Ton pro Programm, nicht pro Browser-Tab oder Web-App. Alles aus einem Browser läuft über denselben Audio-Prozess.
- Bluetooth braucht nach einer Freigabe etwa eine Sekunde, bis wieder Ton kommt. Wer das nicht will, stellt den Ausgang auf „Nie frei“.
- Die Zuordnung „Programm → Gerät“ nutzt dieselbe nicht dokumentierte Windows-Schnittstelle wie der Lautstärkemixer in den Einstellungen.

Einstellungen: `%APPDATA%\Faderust\config.toml`, daneben das Protokoll `faderust.log`, das bei Fehlern hilft.

## Entwicklung

Rust für den Audio-Kern und die Oberfläche ([iced](https://iced.rs), kein WebView2).

| Pfad | Inhalt |
|---|---|
| `crates/engine` | Audio-Kern: Geräte (WASAPI über cpal), Ringpuffer, Drift-Ausgleich, Mix-Matrix, Effekte, Programm-Aufnahme |
| `crates/usbcable` | Faderust Kabel: virtuelles USB-Audiogerät über USB/IP |
| `crates/core` | Logik hinter der Oberfläche: Konfiguration, Geräte, Programme, Kabel, Fernsteuerung, Updater |
| `crates/gui` | Das Programm `faderust`: iced-Fenster, Tray, Autostart |
| `streamdeck` | Stream-Deck-Plugin |

Voraussetzungen: Rust (stable); für das Stream-Deck-Plugin Node.js.

```sh
cargo test
cargo run --release -p faderust
```

- Setup bauen: `makensis` mit `installer/faderust.nsi` (Parameter stehen im Kopf der Datei). Releases entstehen über den Workflow „Release“.
- Engine ohne Oberfläche: `cargo run --release -p faderust-engine --example mixer -- --list`

Vor einem Commit: `cargo fmt`, `cargo clippy -- -D warnings`, `cargo test`. Neue Abhängigkeiten brauchen eine freizügige Lizenz (`cargo deny check`).

## Stream Deck

Das Plugin in [`streamdeck/`](streamdeck/README.md) steuert Faderust vom Elgato Stream Deck: Fader per Drehregler oder Taste, Stummschalten (auch alle Ausgänge auf einmal), feste Pegel, Presets, Windows-Standardgerät und eine fertige Faderust-Seite für das Stream Deck mit 15 Tasten (alles stumm, Presets, Streifen, Master). `com.niklas970.faderust.streamDeckPlugin` aus den [Releases](https://github.com/Niklas970/faderust/releases) doppelklicken (Stream Deck 7.1 oder neuer). Ab da liefert das Setup das Plugin mit: unter „Geräte“ zeigt Faderust, ob eine neuere Plugin-Version bereitliegt, und öffnet sie mit einem Klick in der Stream-Deck-Software, die dann nur noch um Bestätigung bittet.

## Lizenz

[MIT](LICENSE)
