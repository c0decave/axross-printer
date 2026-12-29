[English](README-full.md) | **Deutsch** | [Polski](README-full_pl.md) | [Español](README-full_es.md)

# axross-printer: das ausführliche README

[Kurz-README](../README_de.md) · [Design](DESIGN.md) · [USB](USB.md) · [Änderungsprotokoll](../CHANGELOG.md)

## Was es ist

- Ein Werkzeug, das Druckaufträge **direkt** an einen Drucker sendet: IPP/IPPS, Raw 9100 (AppSocket) mit PJL, LPD (RFC 1179), USB.
- Eine Engine, zwei Oberflächen: `axross-printer` (Befehlszeile) und `axross-printer-gui` (egui). Jede Aktion des Fensters hat ein Gegenstück auf der Befehlszeile.
- Reines Rust, kein Drucksystem, keine Async-Laufzeit, keine C-Bibliothek. Apache-2.0.
- Nur Drucken und schreibgeschützter Status. Kein Scannen, kein Fax, keine Druckerkonfiguration, keine Firmware.
- Vier Sprachen (Deutsch, Englisch, Polnisch, Spanisch): Fenster, Befehlszeile mit `--help`, Dokumentation. Die Sprache kommt aus `--lang xx`, der Einstellung (Fenster: Einstellungen, `language` in `settings.toml`), `AXROSS_LANG` und der Systemsprache; ist sie keine der vier, gilt Deutsch. Logdateien bleiben englisch. Was der Drucker oder das Netz meldet (IPP-Werte, PJL, Fehlertexte des Systems, Dateinamen), wird unverändert angezeigt; Statusgründe bekommen neben dem Schlüsselwort eine Beschreibung.

## Plattformen

| | Linux | macOS | Windows |
|---|---|---|---|
| IPP/IPPS, Raw 9100, LPD, mDNS, SNMP | gebaut und getestet | in CI gebaut, nicht von Hand gelaufen | in CI gebaut, nicht von Hand gelaufen |
| USB | `/dev/usb/lp*` oder nusb | nusb (ungeprüft) | `usbprint` (ungeprüft, hier nicht kompiliert) |
| Fenster | X11 und Wayland | ja | ja |

## Installation

- `cargo build --release` liefert `target/release/axross-printer` und `axross-printer-gui`.
- `axross-printer-gui --install-desktop-entry` fügt den Eintrag im Anwendungsmenü hinzu (Symbol, App-ID `io.github.c0decave.axross-printer`, Namen und Beschreibung in vier Sprachen); `--remove-desktop-entry` entfernt genau das, was es geschrieben hat.
- Release-Dateien (nach dem ersten Release): die Programme einzeln für Linux, macOS und Windows, Archive mit beiden, ein AppImage und ein DMG des Fensters; siehe [RELEASING.md](RELEASING.md). Distributionspakete bauen mit `--no-default-features --features system-certs` (keine Update-Prüfung; der Paketmanager aktualisiert).
- Die macOS-Programme und die App sind nicht von Apple signiert und nicht notarisiert: Gatekeeper verlangt, dass du sie einmal erlaubst (Systemeinstellungen › Datenschutz & Sicherheit › Trotzdem öffnen). Die Signatur, die die Updates prüfen, ist die des Maintainers selbst und hängt nicht davon ab.
- **Beenden**: Die Schaltfläche „Beenden“, Strg+Q (Cmd+Q auf macOS) und der Schließen-Knopf des Fensters tun dasselbe; solange Druckaufträge laufen oder warten, fragt das Fenster zuerst: weiter warten, Aufträge abbrechen und beenden oder trotzdem beenden. Ein wartender Auftrag geht nie ohne diese Frage verloren. Ein SIGTERM/SIGINT, „Beenden“ im macOS-Dock oder „trotzdem beenden“ beenden das Programm ohne sie, aber dann werden die unfertigen Aufträge im Log (warn) genannt, und der nächste Start sagt, welche unterbrochen wurden (und führt sie im Verlauf auf).
- **Updates**: standardmäßig aus - GitHub wird nichts gefragt. Info › Updates: „Bescheid sagen, wenn eines erscheint“ (eine Anfrage am Tag) oder „Von selbst herunterladen und einspielen“ (nie ein Neustart); „Nach Updates suchen…“ fragt einmal. `axross-printer update [--check]` tut dasselbe in der Befehlszeile, nur wenn du es ausführst. Ein Release wird nur genommen, wenn sein `SHA256SUMS` eine gültige Signatur des im Programm eingebauten Release-Schlüssels trägt und die SHA-256 der Datei sowie ein Lauf des neuen Programms (`--self-test`) stimmen; das alte Programm bleibt als `<Name>.previous`. `AXROSS_PRINTER_NO_UPDATE_CHECK=1` hält die Prüfungen im Hintergrund aus.

## Drucker

- Adressformen: `ipps://host[:631]/ipp/print`, `ipp://...` (je Drucker freizuschalten), `socket://host[:9100]`, `lpd://host/queue`, `usb://Hersteller/Modell?serial=...`.
- `-P` nimmt einen gespeicherten Namen oder eine Adresse.
- Gespeicherte Drucker: `printers.toml` in `~/.config/axross-printer` (`%APPDATA%` unter Windows, `~/Library/Application Support` unter macOS), keine Geheimnisse darin.
- Das **Profil** eines Druckers (Raw, LPD, USB): `language` (`pclxl`, `pcl`, `ps`, `pdf`, `pwg`, `urf`), `dpi`, `color`, `duplex`, `paper`, `pjl`, `snmp`.
- `add` ohne `--language` fragt den Drucker (PJL `INFO CONFIG`, SNMP-Interpretertabelle, USB-Geräte-ID), sagt, woher die Antwort kam, und bevorzugt PCL XL, dann PostScript, dann PCL 5. Sagt der Drucker nichts, hört es auf: **das Programm rät nie**.
- `known_printers.toml` enthält die Zertifikats-Pins (SHA-256 des Blattzertifikats, je `host:port`).

## Befehle

- `discover [--timeout S] [--subnet CIDR] [--usb] [--json]`: mDNS (`_ipps._tcp`, `_ipp._tcp`, `_pdl-datastream._tcp`, `_printer._tcp`), die Suche in 631/9100/515 in einem privaten /22 bis /30 auf Wunsch, USB.
- `add NAME ADRESSE [--language L] [--queue Q] [--dpi N] [--paper P] [--mono] [--duplex] [--pjl|--no-pjl] [--allow-plain-ipp] [--no-snmp] [--no-check]`, `add NAME --usb [N]`, `remove`, `printers`.
- `info -P P`: Modell, Formate, Auflösungen, Medien, Seiten, was der Drucker spricht und woher man das weiß; `status -P P`: Zustand, Gründe, Meldung, Verbrauchsmaterial, Seitenzähler.
- `print DATEI... -P P` mit `-n/--copies`, `--duplex long|short|off`, `--media`, `--color|--gray|--mono`, `--quality`, `--pages 1-3,7`, `--orientation`, `--scale fit|fill|none`, `--dpi`, `--format`, `--title`, `--hide-name`, `--wait`, `--as-is` / `--raw-file`, `--pjl-wrap`, `--render`, `--no-scan-warnings`, `--strict-scan`.
- `print --dry-run` zeigt den Plan (und die Validate-Job-Antwort des Druckers); `--save DATEI` schreibt die umgewandelten Daten; `--offline LANG --save DATEI` wandelt ohne Drucker um.
- `jobs -P P [--all]`, `cancel -P P ID`, `identify -P P`, `trust -P P [--remove]`, `history [--clear]`, `gui`.
- Verbindungsoptionen: `--timeout`, `--trust-fingerprint SHA256:..`, `--replace-pin`, `--insecure-tls`, `--allow-plain-ipp`, `--user` mit `--password-file`/`--password-stdin`/`AXROSS_PRINTER_PASSWORD`, `--community`, `--json`, `--debug`; dazu `--lang xx`.
- Exit-Codes: 0 ok, 1 lokaler Fehler, 2 Aufruf, 3 Drucker nicht erreichbar, 4 Drucker hat abgelehnt, 5 Zertifikatsvertrauen, 6 Umwandlung fehlgeschlagen oder abgelehnt.
- Das Fenster, aus einem Terminal gestartet, geht in den Hintergrund (`-F`, `--foreground` oder `--debug` halten es dort).
- Bei der Bestätigung eines Zertifikats auf der Befehlszeile gilt „yes“ und das Wort der Sprache („ja“, „tak“, „sí“).

## Ein besseres Protokoll desselben Druckers

Nach jeder erfolgreichen Verbindung (`add`, `print`, `status`, `info`, die Aktualisierung des Fensters) prüft das Programm auf einem Worker und innerhalb weniger Sekunden, ob **dasselbe Gerät** auch etwas Besseres spricht, und **schlägt** es **vor**. Es verzögert oder blockiert nie einen Auftrag: Die Befehlszeile fragt, nachdem das Ergebnis des Auftrags gezeigt wurde, das Fenster fragt auf einem Worker.

- **Was gefragt wird**: IPPS (631, dann 443 mit `/ipp/print`; nur Get-Printer-Attributes, mit dem Zertifikats-Pin), unverschlüsseltes IPP (631, schreibgeschützt), Raw 9100 (ein bloßes Verbinden; PJL `INFO ID` nur, wenn das Profil des Druckers sagt, dass er PJL spricht), LPD 515 (ein bloßes Verbinden, kein Auftrag), die DNS-SD-Einträge, die die Suche schon gefunden hat, SNMP (Seriennummer und MAC der Printer-MIB), wenn der Drucker SNMP an hat. An einen geprüften Endpunkt geht nie eine Anmeldung.
- **Dasselbe Gerät, belegt**: durch `printer-uuid` (IPP), die DNS-SD-UUID, die Seriennummer (IPP-Geräte-ID, PJL, SNMP, USB-Geräte-ID) oder die MAC. Beide Seiten müssen eine Kennung derselben Art haben, und sie muss übereinstimmen; eine abweichende (eine andere UUID am anderen Port) schließt den Endpunkt aus. Die Adresse allein ist nie ein Beleg. Ein USB-Drucker, der auch im Netz ist, wird gezeigt, wenn seine Seriennummer zu der eines Netzwerkdruckers passt; USB wird nie zum Umstellen gedrängt.
- **Rangfolge**: IPPS (verschlüsselt, voller Status, Formatabstimmung, Verbrauchsmaterial) vor IPP vor 9100 mit PJL vor LPD. Unverschlüsseltes `ipp://` ist je Drucker freizuschalten, also wird es nur für einen Drucker vorgeschlagen, der schon etwas Schlechteres nutzt **und** mit `--allow-plain-ipp` gespeichert wurde; sonst wird es als „verfügbar, unverschlüsselt“ erwähnt.
- **Ein Vorschlag**: `info:`-Zeile der Befehlszeile auf stderr; `axross-printer upgrade -P NAME [--to ipps|ipp|raw] [--check] [--revert] [--never] [--probe|--no-probe]`; im Fenster ein Hinweis am Drucker mit **Umstellen**, **Jetzt nicht** (eine Woche) und **Nie für diesen Drucker**, danach **Zurückstellen**. Eine Umstellung behält das alte Profil als `fallback` des Druckers (eine Ebene), prüft die Identität über den neuen Endpunkt noch einmal und legt dessen Zertifikat erst danach fest. Ein zum ersten Mal gesehenes Zertifikat geht durch die übliche Vertrauensfrage.
- **Einstellung**: `auto_upgrade_ipps` in `settings.toml` (Einstellungen: „Automatisch auf IPPS umstellen, wenn derselbe Drucker es anbietet“), **standardmäßig aus**. An: Ein belegter IPPS-Endpunkt mit festgelegtem Zertifikat wird sofort genommen; ein neues Zertifikat bestätigst weiterhin du, unverschlüsseltes IPP wird auf diesem Weg nie gewählt.
- **Zwischengespeichert und begrenzt**: Die Antwort steht in `alternatives.toml` und gilt einen Tag; sie wird neu erfragt, wenn sich die Adresse änderte oder nach einer gescheiterten Verbindung. Jeder Endpunkt hat kurze Zeitgrenzen und die ganze Prüfung fünf Sekunden. `no_probe` („nach besseren Protokollen suchen“ aus, `add --no-probe`, `upgrade --no-probe`) und „Nie“ senden gar keinen Prüfverkehr; `--no-upgrade-check` überspringt ihn für einen Lauf.
- Nicht automatisch: das Zurückgehen auf den Rückfall nach einem gescheiterten Auftrag (`upgrade --revert` / „Zurückstellen“ tun es auf Wunsch).

## Dateibrowser, Ziehen und Ablegen, Stapel

Der Reiter **Dateien** des Fensters ist ein kleiner Dateimanager, der weiß, was ein Drucker annehmen kann.

- **Navigieren**: Zurück, Vor, Hoch, Home, Neu laden; eine bearbeitbare Pfadleiste (`~` ist dein Home-Ordner); Orte (Home, Schreibtisch, Dokumente, Downloads, eingehängte Laufwerke), Lesezeichen, die du mit „Ordner als Lesezeichen“ anlegst, zuletzt besuchte Ordner. Lesezeichen, der letzte Ordner, der Filter (nur Druckbares oder alle Dateien), versteckte Dateien und die Sortierung stehen in `ui.toml` im Konfigurationsordner (unter dem Lock des Speichers in eine temporäre Datei geschrieben, die umbenannt wird).
- **Liste**: Name, Größe, Typ, geändert (UTC); ein Klick auf die Kopfzeile sortiert (Ordner bleiben oben). Standardmäßig steht nur Druckbares in der Liste (PDF, PostScript, PCL / PCL XL, PNG, JPEG, TIFF, PWG, URF, Text); „Alle Dateien“ zeigt den Rest.
- **Filter und Suche**: Tippen filtert den Ordner sofort (ohne Groß-/Kleinschreibung; ein Text mit `*` oder `?` ist ein Glob, der auf den ganzen Namen passen muss, sonst eine Teilzeichenkette). Enter oder „Unterordner durchsuchen“ sucht unterhalb des aktuellen Ordners auf einem Worker: Treffer erscheinen währenddessen, die nächsten zuerst, bis zu 12 Ebenen, 2000 Treffer und 20000 Ordner; nicht lesbare Ordner werden gezählt und übersprungen; symbolische Verknüpfungen werden nie betreten, eine Schleife kann die Suche also nicht fangen; „Suche stoppen“ beendet sie und behält das Gefundene.
- **Dateioperationen**: Neuer Ordner, Umbenennen (F2), Kopieren / Ausschneiden / Einfügen (Strg+C / Strg+X / Strg+V) im Browser, Verschieben durch Ziehen auf eine Ordnerzeile, Löschen, „Im Dateimanager zeigen“. Lange Kopien laufen auf einem Worker mit Fortschrittsbalken und Abbrechen; ein Namenskonflikt fragt Ersetzen / Beide behalten / Überspringen (und „für alle“), ebenso ein Umbenennen auf einen Namen, den eine andere Datei trägt (ein Umbenennen ersetzt nie von selbst); Löschen, Kopieren und Verschieben gehen nie in einen Einhängepunkt (ein anderes Laufwerk im Ordner): Sie lehnen mit einer Meldung ab; scheitert eine Datei, wird das gemeldet und der Rest läuft weiter; eine Verknüpfung wird als Verknüpfung kopiert und gelöscht, Pipes, Geräte und Sockets werden nie geöffnet; eine Kopie wird unter einem temporären Namen geschrieben und umbenannt, ein abgebrochenes Kopieren hinterlässt also keine halbe Datei. **Löschen ist endgültig und fragt vorher: Es gibt keinen Papierkorb** (eine Lücke mit Absicht: Die Crate `trash` brächte für die Desktop-Anbindung einen großen Abhängigkeitsbaum mit; sie kann später hinter dem Supply-Chain-Gate ergänzt werden).
- **Vorschau** der ausgewählten Datei, nur wenn sie billig ist: die ersten Zeilen einer Textdatei (8 KiB gelesen), die erste Seite eines PDFs oder Bildes über denselben Renderer und dasselbe Zeitbudget wie das Drucken (Dateien über 32 MiB und alles, was keine gewöhnliche Datei ist, bekommen keine; die Größe wird vor dem Lesen geprüft, und ein PDF, dessen Bilder oder Datenströme mehr als das Speicherbudget der Vorschau bräuchten, bekommt keine, mit dem Grund). PostScript- und PCL-Dateien werden nicht gerendert.
- **Tastatur**: Enter öffnet einen Ordner oder druckt die ausgewählten Dateien, Rücktaste geht hoch, Alt+Links / Alt+Rechts zurück und vor, Pfeile, Umschalt+Pfeile, Pos1/Ende, Strg+A, Entf, F2, F5, Strg+Umschalt+N, Strg+F (Filter), Strg+L (Pfad), Esc und Tippsuche (der erste Name, der mit dem Getippten beginnt). Strg- und Umschalt-Klick wählen mehrere Dateien aus. (Ein Gummiband zum Auswählen gibt es noch nicht.)
- **Friert nie ein**: Das Fenster berührt das Dateisystem nie; jedes Auflisten, Suchen, jede Vorschau und Operation läuft auf einem Worker-Thread. Ein Ordner, der nicht antwortet (ein hängender Netzwerk-Mount), zeigt „Ordner wird gelesen...“, und du kannst woanders hingehen; höchstens 12 Anfragen dürfen gleichzeitig auf das Dateisystem warten, dann sagt der Worker es; eine Anfrage, die binnen einer Minute nicht zurückkommt, wird aufgegeben (ihr Platz ist wieder frei). Zeitbudget-Tests lassen das Fenster gegen ein Dateisystem laufen, das stehenbleibt.

**Ziehen und Ablegen.** Lege Dateien aus deinem Dateimanager auf einen Drucker in der Liste: Der Druckdialog öffnet sich mit diesem Drucker; an anderer Stelle abgelegt, gehen sie an den ausgewählten Drucker. Die im Browser ausgewählten Dateien lassen sich genauso auf einen Drucker ziehen. Ein abgelegter Ordner fragt zuerst: Er sagt, wie viele druckbare Dateien er enthält (Unterordner nur, wenn du das Kästchen ankreuzt), und druckt, was du bestätigst.

**Mehrere Dateien drucken.** Wählst du mehrere Dateien aus und drückst Drucken, oder legst du mehrere ab, öffnet sich der Druckdialog als Stapel: Die Optionen gelten für jede Datei, Plan und Vorschau zeigen die erste. Drücke Drucken, und unten erscheint die **Warteschlange**: ein Auftrag je Datei mit eigenem Zustand (wartet, wird geprüft, wird gesendet, fertig, fehlgeschlagen, abgebrochen), einem Fortschrittsbalken, der Angabe „unverändert“ oder „gerendert“ und Abbrechen; „Alle abbrechen“ und „Fertige entfernen“. Eine fehlgeschlagene Datei hält die anderen nie auf. Die Dateien gehen standardmäßig nacheinander; „alle auf einmal“ ist für IPP-Drucker (Raw 9100, LPD und USB nehmen einen Auftrag nach dem anderen, was auch verlangt wurde) und sendet höchstens `parallel_jobs` Dateien zusammen (Einstellungen, `settings.toml`, Standard 3, höchstens 8). Eine Scan-Warnung (siehe SCANNER.md) steht in der Zeile der Datei mit einem „Details“-Link und hält den Stapel nie an. Im strengen Modus fragt eine Datei mit nicht prüfbarem Code, mit „diese und alle übrigen Dateien des Stapels trotzdem senden“; benannte Drucker-Steuerbefehle werden für jede Datei abgelehnt.

**Befehlszeile.** `axross-printer print a.pdf b.ps c.png -P office` druckt der Reihe nach und gibt eine Ergebniszeile je Datei und eine Zusammenfassung aus. Standardmäßig hält ein Fehler die übrigen nicht auf (`--continue-on-error`); `--stop-on-error` hört nach dem ersten Fehler auf. Der Exit-Code bei mehreren Dateien ist 0 (alle gingen durch), 1 (mindestens eine scheiterte) oder 2 (Aufruf); bei einer Datei behält er die besonderen Codes oben.

## Wie ein Auftrag entschieden wird

**Unverändert senden** kommt vor allem anderen, wenn du es verlangst: `print --as-is` (Alias `--raw-file`), das Kästchen „Datei unverändert senden (keine Umwandlung)“ im Fenster oder die Einstellung „Dateien möglichst immer unverändert senden“ (ein Drucker kann eine eigene Wahl haben; `add NAME ADRESSE --as-is|--render` oder das Kästchen auf der Seite des Druckers). Die Bytes der Datei gehen unverändert hinaus: Nichts wird gerendert, umgewandelt oder umhüllt, egal welches Format. IPP: Print-Job mit dem erkannten Format (`application/pdf`, `application/postscript`, `application/vnd.hp-PCL`, `image/jpeg`, `image/png`, `image/pwg-raster`, `image/urf`, ... oder `application/octet-stream`); ein Format, das der Drucker nicht aufführt, ist eine Warnung und wird trotzdem gesendet. Raw 9100 und USB: nur die Bytes, auch wenn das Profil des Druckers PJL sagt; `--pjl-wrap` fügt nur den Rahmen hinzu (UEL, `@PJL JOB`, `EOJ`) mit Kopien, Duplex und Papier, nie `ENTER LANGUAGE`. LPD: die binäre Datendatei (`l`) wie immer. Optionen, die Rendern bräuchten (Skalierung, `--dpi`, `--format`, Ausrichtung und Seitenbereiche bei Raw-Druckern), werden mit einer Warnung ignoriert; IPP-Auftragsattribute (Kopien, Seiten, Medien, Farbe, Seitenbereiche, die der Drucker anwendet) gehen weiterhin mit; bei Raw, LPD und USB brauchen Kopien, Duplex und Papier `--pjl-wrap`. Die Einstellung „möglichst“ gilt nur für eine Datei, deren Format der Drucker annimmt; andere Dateien werden wie unten umgewandelt. `--render` schaltet die Einstellung für einen Lauf ab. Der Scanner sieht die Datei weiterhin so durch, wie die Scan-Einstellungen es sagen (standardmäßig nur warnen). Die Vorschau des Druckdialogs zeigt nur unser eigenes Rendern.

1. **Fertige Druckerdaten** (PostScript, PCL, PCL XL, PWG, URF): durchgesehen (standardmäßig nur Warnung), dann gesendet, wenn der Drucker sie spricht, sonst abgelehnt.
2. **PDF, und der Drucker nimmt PDF**: unberührt gesendet; Optionen werden zu IPP-Attributen (`copies`, `sides`, `media`, `print-color-mode`, `page-ranges`, ...).
3. **Bild oder Text, und der Drucker nimmt PDF**: in ein PDF verpackt (Bild: Flate RGB, höchstens 300 dpi des Papiers).
4. **JPEG, und der Drucker nimmt `image/jpeg`** (kein PDF): unverändert gesendet.
5. **Sonst gerendert** (hayro für PDF, `image` für Bilder) Seite für Seite und kodiert: PWG Raster, dann URF, PCLm, PCL XL, PostScript, PCL 5, was der Drucker in dieser Reihenfolge zuerst nennt. Die Auflösung ist die dem Gewünschten nächste des Druckers (300 dpi normal, 600 hoch, 150 Entwurf).
6. Nichts passt: ein Fehler, der aufzählt, was der Drucker annimmt.
7. Über IPP wird der Auftrag mit Validate-Job geprüft, bevor Daten gesendet werden; Kopien gehen dort als Attribut und bei Raw, LPD und USB in die Daten.

## Sicherheit

- **IPPS**: rustls, TLS 1.2/1.3. Drucker nutzen selbstsignierte Zertifikate, daher wird der SHA-256 des Blattzertifikats beim ersten Mal festgelegt (wie `known_hosts`); die Signatur des Handshakes wird weiterhin geprüft. Ein geändertes Zertifikat ist ein harter Fehler, der beide Fingerabdrücke zeigt; einen Pin zu ersetzen braucht `--trust-fingerprint` plus `--replace-pin` (Befehlszeile) oder das Kästchen „Ich habe verglichen“ (Fenster).
- **Unverschlüsseltes `ipp://`** wird abgelehnt, außer der gespeicherte Drucker ist freigeschaltet; das Fenster warnt vor dem ersten Byte; Passwörter gehen nie darüber.
- **PJL**: Nur `JOB` im Auftragsbereich, `SET` (Kopien, Duplex, Papier, Auflösung), `ENTER LANGUAGE` und `EOJ` lassen sich bauen; Werte werden geprüft; schreibgeschützte `INFO`-Abfragen. Kein Dateisystem, kein `DEFAULT`, kein `INITIALIZE`, keine Einstellungen, kein Expertenmodus.
- **Durchgereichte Dateien** werden durchgesehen (die ganze Datei, jedes UEL-Segment in seiner Sprache; PDFs auch) und in zwei Klassen sortiert. *Steuerung*: PJL außerhalb der Erlaubnisliste, benannte PostScript-Operationen auf der Festplatte und den Systemparametern des Druckers (`setsystemparams`, `startjob`, `deletefile`, `%disk` ...), PCL-Befehle, die dauerhaften Zustand ändern. *Dynamischer Code*: PostScript, das zur Laufzeit Code baut oder nachschlägt (berechnete Operatoren, Durchläufe über `dictstack` und `systemdict`, geänderte Prozeduren, `stopped` auf berechneten Objekten, binäre Tokens, eine unbekannte Seitenbeschreibungssprache). **Standardmäßig sind beide nur eine Warnung** (stderr-Zeilen auf der Befehlszeile, ein Banner mit „Details“ im Fenster), und die Datei wird gesendet. `--no-scan-warnings` (oder die Einstellung, `scan_warnings = false` in `settings.toml`) schaltet Prüfung und Warnungen ab. Der strenge Modus auf Wunsch (`--strict-scan`, `strict_scan = true` oder das Kästchen in den Einstellungen) bringt die alte Regel zurück: Steuerung wird abgelehnt, außer mit `--allow-printer-control` (nur Befehlszeile), dynamischer Code braucht `--allow-dynamic-ps` oder den Bestätigungsdialog; außerhalb des strengen Modus werden diese beiden Optionen angenommen und bewirken nichts. Bekannte Treiber-Redewendungen in einem DSC-Dokument gehen durch. Eine heuristische Sperre, keine Sandbox, und eine Freigabe heißt, dass der Drucker die Datei ausführt: [SCANNER.md](SCANNER.md).
- **Feindliche Drucker und Dateien**: Jeder Parser (IPP, HTTP-Kopf und Chunks, SNMP-BER, PJL, Geräte-ID) hat Grenzen für Größe, Tiefe und Anzahl und wird mutationsgetestet; Text aus dem Netz wird von Steuerzeichen befreit; PDF-Rendern hat ein Zeit- und Speicherbudget auf einem eigenen Thread.
- Zugangsdaten: aus einer Datei, von stdin oder aus der Umgebung, nie in argv, nie im Log. Keine Telemetrie.

## Stand der Teile

- IPP: Get-Printer-Attributes, Print-Job, Validate-Job, Get-Jobs, Get-Job-Attributes, Cancel-Job, Identify-Printer; 2.0 mit Rückfall auf 1.1; Basic-Anmeldung nur über TLS.
- Raw 9100 mit geordnetem Schließen, PJL-Rahmen und Status; LPD mit der Steuerdatei, der echten Datengröße und einem reservierten Quellport nur, wenn der Drucker darauf besteht und der Prozess ihn binden darf.
- SNMP v2c mit Rückfall auf v1 (eigenes BER): Verbrauchsmaterial, Interpreter und Seitenzähler der Printer-MIB; Zustand aus Host Resources.

## Was geprüft ist

- Hier geprüft: IPP, HTTP, TLS-Pinning, 9100, PJL, LPD, SNMP, mDNS-Zusammenführung, Planer, Scanner, Renderer, Abläufe des Fensters und die Budgets gegen das Einfrieren, alles gegen Fakes auf Loopback (die Testkit-Crate wird nicht ausgeliefert).
- **PWG Raster und URF sind byte-identisch zu Dateien, die CUPS geschrieben hat** (Kopfaufbau, Zeilenkodierung; siehe `crates/axross-printer-raster/tests`). Die PWG-Konstanten stammen aus `cups/raster-stream.c`.
- PCLm-Ausgabe lässt sich über hayro wieder rendern; die PCL-XL-Tags stammen aus den gemeinfreien Tabellen von PCLParaphernalia. **PCLm, PCL XL, PCL 5 und PostScript sind experimentell**: Sie sind gegen unsere eigenen Leser und gegen einen unabhängigen, nach den Spezifikationen geschriebenen Decoder geprüft (`scripts/xcheck/xcheck.py`, Python-Standardbibliothek), nie gegen Ghostscript oder einen Drucker.
- **Nicht geprüft**: jeder echte Drucker (Netzwerk-IPP/AirPrint, Raw 9100/PJL, USB), der Windows-Code für `usbprint`, nusb unter macOS, mDNS unter Windows und macOS, die SNMP-OIDs gegen RFC 3805, PCL-XL-JPEG/RLE (nicht umgesetzt: rohe Zeilen), PCL-5-Farbe (nicht umgesetzt: Schwarzweiß).
- Bekannte Grenzen: keine Quirks-Tabelle, keine WSD-Suche, kein IPP-USB, kein SMB, keine druckerseitige Auftragsliste für Raw/LPD/USB, hostbasierte Drucker (GDI/SPL/ZjStream) lassen sich nicht ansteuern.

## Entwicklung

- `cargo test --workspace`; `cargo clippy --workspace --all-targets -- -D warnings`; `cargo fmt --check`.
- Kataloge der Sprachen: `crates/axross-printer-core/i18n/{de,en,pl,es}.tsv`, geprüft von `scripts/kit/check_catalogs.py` (alle vier vollständig, gleiche Platzhalter, Pluralformen) und von Tests (Glyphen der mitgelieferten Schriften, keine fest eingetippten Texte im Fenster, das Fenster passt in jeder Sprache). Neue Texte gehen immer über `t!`.
- Bilder: `AXP_SCREENSHOTS=docs/screenshots cargo test -p axross-printer-gui screenshots -- --ignored` (Software-Rasterizer, keine GPU); `AXP_SCREENSHOTS_CHECK=docs/screenshots` vergleicht.
- `AXP_REF_URF=/pfad/urf_test_file_4pg.urf cargo test -p axross-printer-raster -- --ignored` prüft URF gegen die 17-MB-Referenzdatei von libcupsfilters.
- Lieferkette: `security/` (das axross-Cargo-Gate, ein geprüfter Eintrag je Crate, 14 Tage Mindestalter); `kit.lock` pinnt die gemeinsamen Module `diag`, `desktop-entry` und `i18n`.
- Symbole: `crates/axross-printer-gui/packaging/icons` (erzeugt von `make_icons.py` aus axross-shared).
