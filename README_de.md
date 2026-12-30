[English](README.md) | **Deutsch** | [Polski](README_pl.md) | [Español](README_es.md)

# axross-printer

Drucke **direkt auf dem Drucker**: IPP/IPPS (AirPrint, IPP Everywhere), Raw-Port 9100 mit PJL, LPD und USB. Kein CUPS, kein Windows-Spooler. Linux, macOS und Windows, als Befehlszeile und als egui-Fenster, die sich eine Engine teilen.

**Status: 0.1.0, das erste Release. Noch nicht an echten Druckern getestet.** Die automatischen Tests laufen in der CI unter Linux, Windows und macOS durch, gegen Fake-Drucker auf Loopback und Referenzdateien, die CUPS geschrieben hat; **ein echter Drucker wurde noch nie benutzt** (Netzwerk, Raw 9100, USB), und unter Windows und macOS wurden die Programme noch nicht von Hand ausprobiert (siehe [was geprüft ist](docs/README-full_de.md#was-geprüft-ist)).

![Druckerliste, Status, Verbrauchsmaterial und die Warteschlange (auf Deutsch)](docs/screenshots/main-dark-de.png)

| Einstellungen (auf Deutsch) | Druckdialog mit Vorschau | Zertifikatsfrage |
|---|---|---|
| ![Einstellungen](docs/screenshots/settings-dark-de.png) | ![Drucken](docs/screenshots/print-dark.png) | ![Vertrauen](docs/screenshots/trust-dark.png) |

(Die weiteren Bilder zeigen die englische Oberfläche: [Drucker hinzufügen](docs/screenshots/add-dark.png), [Dateibrowser](docs/screenshots/files-dark.png), [Warteschlange](docs/screenshots/batch-dark.png). Dunkel ist die Voreinstellung, es gibt auch einen hellen Modus.)

## Warum

1. **Direkt**: spricht IPP, Raw 9100, LPD und USB selbst; im Betriebssystem ist nichts zu installieren oder einzurichten.
2. **PDF unverändert durchgereicht**, wenn der Drucker PDF annimmt, damit du die eigene Qualität des Druckers behältst.
3. **Eigene Renderer und Encoder** (PWG Raster und Apple URF, byte-genau gegen CUPS; PCLm, PCL XL, PCL 5 und PostScript sind **experimentell**: gegen unabhängige Decoder geprüft, noch nicht an echten Druckern), wenn er es nicht tut: reines Rust, kein Ghostscript, keine GPL.
4. **Rät nie die Sprache eines Druckers**: Raw-, LPD- und USB-Drucker bekommen ein Profil, gefunden per PJL, SNMP oder USB-Geräte-ID, oder von dir gesetzt.
5. **IPPS als Standard, mit Zertifikats-Pinning** (Vertrauen beim ersten Mal): Du siehst den Fingerabdruck, ein geändertes Zertifikat ist ein harter Fehler. Unverschlüsseltes `ipp://` nur je Drucker und mit Warnung.
6. **Status, den man lesen kann**: Zustand, Gründe, Verbrauchsmaterial, Seitenzähler, Auftragswarteschlange, Abbrechen, Identifizieren (IPP, SNMP Printer-MIB, PJL).
7. **Suche**: mDNS/DNS-SD, eine Subnetz-Suche auf Wunsch, USB-Drucker.
8. **Vorsichtig von Grund auf**: PJL ist ein typisierter Builder (keine Dateisystem- oder Einstellungsbefehle); fertige PS/PCL-Dateien (und unverändert gesendete PDFs) werden durchgesehen, und die Prüfung ist eine heuristische Sperre, keine Sandbox: Benannte Drucker-Steuerbefehle (PJL-Dateisystem, `setsystemparams`, die Festplatte des Druckers) und PostScript, das zur Laufzeit Code baut, sind eine **Warnung** mit den Gründen, und die Datei wird gesendet: Standardmäßig wird nichts blockiert. Die Warnung lässt sich in den Einstellungen abschalten (dann wird nichts geprüft), und ein strenger Modus auf Wunsch (`--strict-scan`, eine Einstellung) bringt die Ablehnungen zurück ([docs/SCANNER.md](docs/SCANNER.md)).
9. **Friert nie ein**: Jeder Socket, jedes USB-Handle und jedes Rendern läuft auf einem Worker mit Zeitbudget und Abbruch; getestet gegen Drucker, die annehmen und dann stehenbleiben.
10. **Unverändert senden, wenn du willst**: `--as-is` (oder das Kästchen, oder eine Einstellung) sendet die Bytes der Datei unverändert, ohne Rendern, ohne Umwandlung, ohne Rahmen; Optionen, die Rendern brauchen, werden mit einer Warnung ignoriert.
11. **Ein Dateibrowser fürs Drucken**: Orte, Lesezeichen, Suche in Unterordnern (blockiert nie, lässt sich stoppen), Kopieren/Verschieben/Umbenennen/Löschen, eine Vorschau der ersten Seite; Dateien auf einen Drucker ziehen, oder viele auswählen und als Stapel drucken: ein Auftrag je Datei in einer Warteschlange, in der ein Fehler nie die anderen aufhält.
12. **Sucht ein besseres Protokoll, schaltet nie hinter deinem Rücken um**: Nach einer erfolgreichen Verbindung prüft das Programm (im Hintergrund, begrenzt, höchstens einmal am Tag), ob *derselbe* Drucker, belegt durch UUID, Seriennummer oder MAC und nie durch die Adresse allein, auch IPPS oder ein anderes besseres Protokoll spricht, und schlägt es vor: eine `info:`-Zeile, ein Hinweis im Fenster mit Umstellen / Jetzt nicht / Nie. Die alte Adresse bleibt als Rückfall; ein neues Zertifikat geht weiter durch die Vertrauensfrage; unverschlüsseltes `ipp://` wird nur erwähnt.
13. **Keine Telemetrie, kein Server**: Nichts wartet auf Verbindungen; nur während der Druckersuche hört es auf die mDNS-Antworten der Drucker (UDP 5353, lokales Netz; eine Firewall fragt vielleicht nach). Der einzige Verkehr geht zu Druckern, die du nennst oder im lokalen Netz findest - und nur, wenn du es einschaltest oder darum bittest, eine Anfrage am Tag an GitHub nach neuen Releases (signiert; standardmäßig aus).
14. **Vier Sprachen**: Deutsch, Englisch, Polnisch und Spanisch, im Fenster, auf der Befehlszeile (`--help` eingeschlossen) und in der Dokumentation. Die Systemsprache entscheidet (sonst Deutsch); `--lang xx`, sonst `AXROSS_LANG`, sonst die Einstellungen überschreiben sie (in dieser Reihenfolge), und die Einstellungen schalten sofort um.

### Eine fertige `.ps`-, `.pcl`- oder `.prn`-Datei senden

Der Scanner ist ehrlich darüber, was er kann: PostScript ist eine Programmiersprache, also kann er eine Datei nicht als harmlos beweisen. Was er **zuverlässig** tut: Er findet benannte Geräteoperationen im Text und PJL außerhalb einer Erlaubnisliste. Was er **nicht** kann: durch ein Programm hindurchsehen, das berechnet, was es ausführt. Eine solche Datei bekommt eine deutliche Warnung mit den Gründen und wird gesendet (der Standard; der strenge Modus, auf Wunsch, lehnt stattdessen ab, und dann entscheidest du je Datei). Viele Treiber schreiben solche Dateien, es ist also kein Beweis für einen Angriff; eine zu senden heißt trotzdem, dass der Drucker den Code der Datei ausführt. Beim Drucken eines PDFs oder eines Bildes gibt es dieses Problem nie. Einzelheiten, was geprüft ist und die Grenzen: [docs/SCANNER.md](docs/SCANNER.md).

## Schnellstart

Aus dem Quelltext (Rust 1.95 oder neuer):

```sh
cargo build --release                         # target/release/axross-printer und axross-printer-gui

axross-printer discover                       # Drucker in diesem Netz (mDNS); --usb, --subnet 192.168.1.0/24
axross-printer add office ipps://printer.local/ipp/print      # bittet dich, das Zertifikat zu bestätigen
axross-printer add labels socket://10.0.0.7 --language pclxl  # Raw 9100: sag, was er spricht (oder lass `add` den Drucker fragen)
axross-printer status -P office               # Zustand, Verbrauchsmaterial, Seitenzähler
axross-printer print report.pdf -P office -n 2 --duplex long --pages 1-3
axross-printer print photo.jpg -P office --media letter --scale fill
axross-printer print job.ps -P labels --as-is                 # die Bytes der Datei, nichts gerendert oder umgewandelt
axross-printer print report.pdf -P labels --dry-run           # was gesendet würde, nichts wird gesendet
axross-printer print a.pdf b.ps c.png -P office               # der Reihe nach, ein Ergebnis je Datei, Exit 0 = alle gingen durch, 1 = eine scheiterte
axross-printer upgrade -P labels --check      # spricht derselbe Drucker auch IPPS? (--to ipps stellt um, --revert geht zurück)
axross-printer jobs -P office                 # die Warteschlange des Druckers;  cancel -P office 12
axross-printer gui --lang de                  # das Fenster (aus einem Terminal geht es in den Hintergrund; -F hält es dort)
```

Mehr: **[das ausführliche README](docs/README-full_de.md)**, das [Design](docs/DESIGN.md), die [USB-Hinweise](docs/USB.md).

## Lizenz

Apache-2.0, siehe [LICENSE](LICENSE).
