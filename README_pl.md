[English](README.md) | [Deutsch](README_de.md) | **Polski** | [Español](README_es.md)

# axross-printer

Drukuj **bezpośrednio na drukarce**: IPP/IPPS (AirPrint, IPP Everywhere), port raw 9100 z PJL, LPD i USB. Bez CUPS, bez bufora wydruku Windows. Linux, macOS i Windows, jako wiersz poleceń i okno egui, które dzielą jeden silnik.

**Status: 0.1.0, pierwsze wydanie. Jeszcze nie testowane na prawdziwych drukarkach.** Testy automatyczne przechodzą w CI w Linuksie, Windows i macOS, na fałszywych drukarkach w pętli zwrotnej i plikach wzorcowych zapisanych przez CUPS; **nie użyto jeszcze żadnej prawdziwej drukarki** (sieć, raw 9100, USB), a w Windows i macOS programów nie wypróbowano ręcznie (zobacz [co jest sprawdzone](docs/README-full_pl.md#co-jest-sprawdzone)).

![Lista drukarek, stan, materiały eksploatacyjne i kolejka (po polsku)](docs/screenshots/main-dark-pl.png)

| Ustawienia (po polsku) | Okno drukowania z podglądem | Pytanie o certyfikat |
|---|---|---|
| ![Ustawienia](docs/screenshots/settings-dark-pl.png) | ![Drukowanie](docs/screenshots/print-dark.png) | ![Zaufanie](docs/screenshots/trust-dark.png) |

(Pozostałe obrazy pokazują angielski interfejs: [dodawanie drukarki](docs/screenshots/add-dark.png), [przeglądarka plików](docs/screenshots/files-dark.png), [kolejka](docs/screenshots/batch-dark.png). Domyślny jest tryb ciemny, jest też jasny.)

## Dlaczego

1. **Bezpośrednio**: sam mówi IPP, raw 9100, LPD i USB; nic do instalowania ani konfigurowania w systemie.
2. **PDF przekazywany bez zmian**, gdy drukarka przyjmuje PDF, więc zachowujesz własną jakość drukarki.
3. **Własne renderery i enkodery** (PWG Raster i Apple URF, bajt w bajt zgodne z CUPS; PCLm, PCL XL, PCL 5 i PostScript są **eksperymentalne**: sprawdzone niezależnymi dekoderami, jeszcze nie na prawdziwych drukarkach), gdy nie przyjmuje: czysty Rust, bez Ghostscripta, bez GPL.
4. **Nigdy nie zgaduje języka drukarki**: drukarki raw, LPD i USB dostają profil, znaleziony przez PJL, SNMP lub identyfikator urządzenia USB, albo ustawiony przez ciebie.
5. **Domyślnie IPPS, z przypinaniem certyfikatów** (zaufanie przy pierwszym użyciu): widzisz odcisk, zmieniony certyfikat to twardy błąd. Zwykłe `ipp://` tylko dla wybranej drukarki, z ostrzeżeniem.
6. **Stan, który da się czytać**: stan, powody, materiały eksploatacyjne, licznik stron, kolejka zadań, anulowanie, identyfikacja (IPP, SNMP Printer-MIB, PJL).
7. **Wykrywanie**: mDNS/DNS-SD, opcjonalne skanowanie podsieci, drukarki USB.
8. **Ostrożne z założenia**: PJL to typowany konstruktor (bez poleceń systemu plików i ustawień); gotowe pliki PS/PCL (oraz PDF wysyłane bez zmian) są skanowane, a skan to heurystyczna zapora, nie piaskownica: nazwane operacje sterujące drukarką (system plików PJL, `setsystemparams`, dysk drukarki) i PostScript budujący kod w trakcie działania to **ostrzeżenie** z powodami, a plik jest wysyłany: domyślnie nic nie jest blokowane. Ostrzeżenie można wyłączyć w ustawieniach (wtedy nic nie jest skanowane), a opcjonalny tryb ścisły (`--strict-scan`, ustawienie) przywraca odmowy ([docs/SCANNER.md](docs/SCANNER.md)).
9. **Nigdy się nie zawiesza**: każde gniazdo, uchwyt USB i renderowanie działa na wątku roboczym z budżetem czasu i anulowaniem; przetestowane na drukarkach, które przyjmują, a potem stają.
10. **Wyślij bez zmian, gdy chcesz**: `--as-is` (albo pole wyboru, albo ustawienie) wysyła bajty pliku bez zmian, bez renderowania, bez konwersji, bez koperty; opcje wymagające renderowania są ignorowane z ostrzeżeniem.
11. **Przeglądarka plików stworzona do drukowania**: miejsca, zakładki, wyszukiwanie w podfolderach (nigdy nie blokuje, można je zatrzymać), kopiowanie/przenoszenie/zmiana nazwy/usuwanie, podgląd pierwszej strony; upuść pliki na drukarkę albo zaznacz wiele i drukuj jako partię: jedno zadanie na plik w kolejce, w której jeden błąd nigdy nie zatrzymuje pozostałych.
12. **Szuka lepszego protokołu, nigdy nie przełącza za twoimi plecami**: po udanym połączeniu program sprawdza (w tle, w ograniczonym czasie, najwyżej raz dziennie), czy *ta sama* drukarka, potwierdzona przez UUID, numer seryjny lub MAC, a nigdy samym adresem, obsługuje też IPPS lub inny lepszy protokół, i go proponuje: wiersz `info:`, powiadomienie w oknie z przyciskami Przełącz / Nie teraz / Nigdy. Stary adres zostaje jako zapasowy; nowy certyfikat nadal przechodzi przez pytanie o zaufanie; zwykłe `ipp://` jest tylko wspominane.
13. **Bez telemetrii, bez serwera**: nic nie czeka na połączenia; tylko podczas szukania drukarek program słucha ich odpowiedzi mDNS (UDP 5353, sieć lokalna; zapora może o to zapytać). Jedyny ruch idzie do drukarek, które podasz lub znajdziesz w sieci lokalnej - oraz, tylko jeśli to włączysz lub o to poprosisz, jedno zapytanie dziennie do GitHuba o nowe wydania (podpisane; domyślnie wyłączone).
14. **Cztery języki**: niemiecki, angielski, polski i hiszpański, w oknie, w wierszu poleceń (łącznie z `--help`) i w dokumentacji. Decyduje język systemu (niemiecki, jeśli to żaden z czterech); Zastępują go, w tej kolejności, `--lang xx`, `AXROSS_LANG` i ustawienia, a ustawienia przełączają od razu.

### Wysyłanie gotowego pliku `.ps`, `.pcl` lub `.prn`

Skaner jest uczciwy co do tego, co potrafi: PostScript to język programowania, więc nie może udowodnić, że plik jest nieszkodliwy. To, co robi **niezawodnie**: znajduje w tekście nazwane operacje na urządzeniu oraz PJL spoza listy dozwolonych. Czego **nie potrafi**: przejrzeć programu, który sam oblicza, co uruchamia. Taki plik dostaje wyraźne ostrzeżenie z powodami i jest wysyłany (domyślnie; tryb ścisły, opcjonalny, odmawia, a wtedy decydujesz dla każdego pliku). Wiele sterowników zapisuje takie pliki, więc to nie jest dowód ataku; wysłanie takiego pliku nadal oznacza, że drukarka uruchomi kod z pliku. Drukowanie PDF lub obrazu nigdy nie ma tego problemu. Szczegóły, co jest sprawdzone i ograniczenia: [docs/SCANNER.md](docs/SCANNER.md).

## Szybki start

Ze źródeł (Rust 1.95 lub nowszy):

```sh
cargo build --release                         # target/release/axross-printer i axross-printer-gui

axross-printer discover                       # drukarki w tej sieci (mDNS); --usb, --subnet 192.168.1.0/24
axross-printer add office ipps://printer.local/ipp/print      # prosi o potwierdzenie certyfikatu
axross-printer add labels socket://10.0.0.7 --language pclxl  # raw 9100: podaj, czym mówi (albo niech `add` zapyta drukarkę)
axross-printer status -P office               # stan, materiały eksploatacyjne, licznik stron
axross-printer print report.pdf -P office -n 2 --duplex long --pages 1-3
axross-printer print photo.jpg -P office --media letter --scale fill
axross-printer print job.ps -P labels --as-is                 # bajty pliku, nic nie jest renderowane ani konwertowane
axross-printer print report.pdf -P labels --dry-run           # co zostałoby wysłane, nic nie jest wysyłane
axross-printer print a.pdf b.ps c.png -P office               # po kolei, wynik dla każdego pliku, exit 0 = wszystkie przeszły, 1 = jeden zawiódł
axross-printer upgrade -P labels --check      # czy ta sama drukarka obsługuje też IPPS? (--to ipps przełącza, --revert wraca)
axross-printer jobs -P office                 # kolejka drukarki;  cancel -P office 12
axross-printer gui --lang pl                  # okno (z terminala przechodzi w tło; -F zostawia je tam)
```

Więcej: **[pełny README](docs/README-full_pl.md)**, [projekt](docs/DESIGN.md), [uwagi o USB](docs/USB.md).

## Licencja

Apache-2.0, zobacz [LICENSE](LICENSE).
