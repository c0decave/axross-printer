[English](README-full.md) | [Deutsch](README-full_de.md) | **Polski** | [Español](README-full_es.md)

# axross-printer: pełny README

[Krótki README](../README_pl.md) · [Projekt](DESIGN.md) · [USB](USB.md) · [Lista zmian](../CHANGELOG.md)

## Czym jest

- Narzędzie, które wysyła zadania drukowania **bezpośrednio** do drukarki: IPP/IPPS, raw 9100 (AppSocket) z PJL, LPD (RFC 1179), USB.
- Jeden silnik, dwa interfejsy: `axross-printer` (wiersz poleceń) i `axross-printer-gui` (egui). Każda akcja okna ma odpowiednik w wierszu poleceń.
- Czysty Rust, bez systemu drukowania, bez środowiska async, bez biblioteki C. Apache-2.0.
- Tylko drukowanie i stan tylko do odczytu. Bez skanowania, faksu, konfiguracji drukarki i firmware'u.
- Cztery języki (niemiecki, angielski, polski, hiszpański): okno, wiersz poleceń z `--help`, dokumentacja. Język pochodzi, w tej kolejności, z `--lang xx`, `AXROSS_LANG`, ustawienia (okno: Ustawienia, `language` w `settings.toml`) i języka systemu; jeśli to żaden z czterech, obowiązuje niemiecki. Pliki logów pozostają po angielsku. To, co zgłasza drukarka lub sieć (wartości IPP, PJL, teksty błędów systemu, nazwy plików), jest pokazywane bez zmian; powody stanu dostają obok słowa kluczowego opis.

## Platformy

| | Linux | macOS | Windows |
|---|---|---|---|
| IPP/IPPS, raw 9100, LPD, mDNS, SNMP | zbudowane i przetestowane | testy przechodzą w CI, nie uruchamiane ręcznie | testy przechodzą w CI, nie uruchamiane ręcznie |
| USB | `/dev/usb/lp*` lub nusb | nusb (buduje się w CI, nie próbowane z urządzeniem: niesprawdzone) | `usbprint` (buduje się w CI, nie próbowane z urządzeniem: niesprawdzone) |
| Okno | X11 i Wayland | tak | tak |

## Instalacja

- `cargo build --release` daje `target/release/axross-printer` i `axross-printer-gui`.
- `axross-printer-gui --install-desktop-entry` dodaje wpis w menu aplikacji (ikona, identyfikator `io.github.c0decave.axross-printer`, nazwy i opis w czterech językach); `--remove-desktop-entry` usuwa dokładnie to, co zapisał.
- Pliki wydań (od 0.1.0, na stronie wydań w GitHubie): same programy dla Linuksa, macOS i Windows, archiwa z oboma, AppImage i DMG okna; zob. [RELEASING.md](RELEASING.md). Pakiety dystrybucji budują się z `--no-default-features --features system-certs` (bez sprawdzania aktualizacji; aktualizuje menedżer pakietów).
- Programy i aplikacja dla macOS nie są podpisane przez Apple ani notaryzowane: Gatekeeper prosi, żebyś raz na nie zezwolił (Ustawienia systemowe › Prywatność i ochrona › Otwórz mimo to). Podpis sprawdzany przy aktualizacjach to własny podpis opiekuna projektu i nie zależy od tego.
- **Zakończ**: przycisk „Zakończ”, Ctrl+Q (Cmd+Q na macOS) i przycisk zamknięcia okna robią to samo; dopóki zlecenia druku trwają lub czekają, okno najpierw pyta: czekaj dalej, anuluj zlecenia i zakończ albo zakończ mimo to. Czekające zlecenie nigdy nie ginie bez tego pytania. SIGTERM/SIGINT, „Zakończ” w Docku macOS albo „zakończ mimo to” kończą program bez niego, ale wtedy niedokończone zlecenia są wymienione w logu (warn), a następne uruchomienie mówi, które zostały przerwane (i pokazuje je w historii).
- **Aktualizacje**: domyślnie wyłączone - GitHub o nic nie jest pytany. Informacje › Aktualizacje: „Powiedz, gdy jest nowa wersja” (jedno zapytanie dziennie) lub „Pobieraj i instaluj samodzielnie” (nigdy restart); „Sprawdź aktualizacje…” pyta raz. `axross-printer update [--check]` robi to samo w wierszu poleceń, tylko gdy to uruchomisz. Wydanie jest przyjmowane tylko wtedy, gdy jego `SHA256SUMS` ma ważny podpis klucza wydań wbudowanego w program, a SHA-256 pliku i uruchomienie nowego programu (`--self-test`) się zgadzają; stary program zostaje jako `<nazwa>.previous` (okno usuwa go, gdy nowy popracuje minutę). `AXROSS_PRINTER_NO_UPDATE_CHECK=1` wyłącza sprawdzanie w tle. Flatpak i instalacja przez Scoop nigdy nie są zastępowane: program mówi ci, jak go tam zaktualizować.

## Drukarki

- Formy adresów: `ipps://host[:631]/ipp/print`, `ipp://...` (zgoda dla każdej drukarki), `socket://host[:9100]`, `lpd://host/kolejka`, `usb://Producent/Model?serial=...`.
- `-P` przyjmuje zapisaną nazwę lub adres.
- Zapisane drukarki: `printers.toml` w `~/.config/axross-printer` (`%APPDATA%` w Windows, `~/Library/Application Support` w macOS), bez sekretów.
- **Profil** drukarki (raw, LPD, USB): `language` (`pclxl`, `pcl`, `ps`, `pdf`, `pwg`, `urf`), `dpi`, `color`, `duplex`, `paper`, `pjl`, `snmp`.
- `add` bez `--language` pyta drukarkę (PJL `INFO CONFIG`, tablica interpreterów SNMP, identyfikator urządzenia USB), mówi, skąd pochodzi odpowiedź, i woli PCL XL, potem PostScript, potem PCL 5. Jeśli drukarka nic nie mówi, kończy: **program nigdy nie zgaduje**.
- `known_printers.toml` zawiera przypięte certyfikaty (SHA-256 certyfikatu końcowego, dla każdego `host:port`).

## Polecenia

- `discover [--timeout S] [--subnet CIDR] [--usb] [--json]`: mDNS (`_ipps._tcp`, `_ipp._tcp`, `_pdl-datastream._tcp`, `_printer._tcp`), opcjonalne sprawdzanie 631/9100/515 w prywatnej sieci od /22 do /30, USB.
- `add NAZWA ADRES [--language L] [--queue Q] [--dpi N] [--paper P] [--mono] [--duplex] [--pjl|--no-pjl] [--allow-plain-ipp] [--no-snmp] [--no-check]`, `add NAZWA --usb [N]`, `remove`, `printers`.
- `info -P P`: model, formaty, rozdzielczości, nośniki, strony, czym drukarka mówi i skąd to wiadomo; `status -P P`: stan, powody, komunikat, materiały eksploatacyjne, licznik stron.
- `print PLIK... -P P` z `-n/--copies`, `--duplex long|short|off`, `--media`, `--color|--gray|--mono`, `--quality`, `--pages 1-3,7`, `--orientation`, `--scale fit|fill|none`, `--dpi`, `--format`, `--title`, `--hide-name`, `--wait`, `--as-is` / `--raw-file`, `--pjl-wrap`, `--render`, `--no-scan-warnings`, `--strict-scan`.
- `print --dry-run` pokazuje plan (i odpowiedź Validate-Job drukarki); `--save PLIK` zapisuje skonwertowane dane; `--offline LANG --save PLIK` konwertuje bez drukarki.
- `jobs -P P [--all]`, `cancel -P P ID`, `identify -P P`, `trust -P P [--remove]`, `history [--clear]`, `gui`.
- Opcje połączenia: `--timeout`, `--trust-fingerprint SHA256:..`, `--replace-pin`, `--insecure-tls`, `--allow-plain-ipp`, `--user` z `--password-file`/`--password-stdin`/`AXROSS_PRINTER_PASSWORD`, `--community`, `--json`, `--debug`; do tego `--lang xx`.
- Kody wyjścia: 0 ok, 1 błąd lokalny, 2 użycie, 3 drukarka nieosiągalna, 4 drukarka odmówiła, 5 zaufanie do certyfikatu, 6 konwersja nie powiodła się lub została odrzucona.
- Okno uruchomione z terminala przechodzi w tło (`-F`, `--foreground` lub `--debug` zostawiają je tam).
- Przy potwierdzaniu certyfikatu w wierszu poleceń obowiązuje „yes” oraz słowo języka („ja”, „tak”, „sí”).

## Lepszy protokół tej samej drukarki

Po każdym udanym połączeniu (`add`, `print`, `status`, `info`, odświeżenie okna) program sprawdza na wątku roboczym i w ciągu kilku sekund, czy **to samo urządzenie** obsługuje też coś lepszego, i to **proponuje**. Nigdy nie opóźnia ani nie blokuje zadania: wiersz poleceń pyta po pokazaniu wyniku zadania, okno pyta na wątku roboczym.

- **O co pyta**: IPPS (631, potem 443 z `/ipp/print`; tylko Get-Printer-Attributes, z przypiętym certyfikatem), zwykłe IPP (631, tylko odczyt), raw 9100 (samo połączenie; PJL `INFO ID` tylko wtedy, gdy profil drukarki mówi, że obsługuje PJL), LPD 515 (samo połączenie, bez zadania), wpisy DNS-SD znalezione już przy wykrywaniu, SNMP (numer seryjny i MAC z Printer-MIB), gdy drukarka ma włączone SNMP. Do sprawdzanego punktu końcowego nigdy nie idą dane logowania.
- **To samo urządzenie, potwierdzone**: przez `printer-uuid` (IPP), UUID z DNS-SD, numer seryjny (identyfikator urządzenia IPP, PJL, SNMP, USB) lub MAC. Obie strony muszą mieć identyfikator tego samego rodzaju i musi się zgadzać; ten, który się różni (inny UUID na innym porcie), wyklucza punkt końcowy. Sam adres nigdy nie jest dowodem. Drukarka USB, która jest też w sieci, jest pokazywana, gdy jej numer seryjny pasuje do drukarki sieciowej; USB nigdy nie jest przymuszane do przełączenia.
- **Kolejność**: IPPS (szyfrowanie, pełny stan, negocjacja formatów, materiały) przed IPP przed 9100 z PJL przed LPD. Zwykłe `ipp://` wymaga zgody dla każdej drukarki, więc jest proponowane tylko drukarce, która już używa czegoś gorszego **i** została zapisana z `--allow-plain-ipp`; w przeciwnym razie jest wspominane jako „dostępny, bez szyfrowania”.
- **Propozycja**: wiersz `info:` na stderr; `axross-printer upgrade -P NAZWA [--to ipps|ipp|raw] [--check] [--revert] [--never] [--probe|--no-probe]`; w oknie powiadomienie przy drukarce z przyciskami **Przełącz**, **Nie teraz** (na tydzień) i **Nigdy dla tej drukarki**, a po przełączeniu **Przełącz z powrotem**. Przełączenie zachowuje stary profil jako `fallback` drukarki (jeden poziom), ponownie sprawdza tożsamość przez nowy punkt końcowy i dopiero potem przypina jego certyfikat. Certyfikat widziany po raz pierwszy przechodzi przez zwykłe pytanie o zaufanie.
- **Ustawienie**: `auto_upgrade_ipps` w `settings.toml` (okno Ustawienia: „Automatycznie przełączaj na IPPS, gdy ta sama drukarka go oferuje”), **domyślnie wyłączone**. Włączone: potwierdzony punkt końcowy IPPS z przypiętym certyfikatem jest wybierany od razu; nowy certyfikat nadal potwierdzasz ty, zwykłe IPP nigdy nie jest w ten sposób wybierane.
- **Z pamięcią podręczną i ograniczone**: odpowiedź jest w `alternatives.toml` i obowiązuje przez dzień; pytanie powtarza się po zmianie adresu lub po nieudanym połączeniu. Każdy punkt końcowy ma krótkie limity czasu, a całe sprawdzanie pięć sekund. `no_probe` („szukaj lepszych protokołów” wyłączone, `add --no-probe`, `upgrade --no-probe`) i „Nigdy” nie wysyłają żadnego ruchu sprawdzającego; `--no-upgrade-check` pomija go na jedno uruchomienie.
- Nie automatycznie: powrót do zapasowego po nieudanym zadaniu (`upgrade --revert` / „Przełącz z powrotem” robią to na życzenie).

## Przeglądarka plików, przeciąganie, partie

Karta **Pliki** okna to mały menedżer plików, który wie, co drukarka może przyjąć.

- **Nawigacja**: Wstecz, Dalej, W górę, Dom, Wczytaj ponownie; edytowalny pasek ścieżki (`~` to twój katalog domowy); miejsca (Dom, Pulpit, Dokumenty, Pobrane, zamontowane woluminy), zakładki dodawane przez „Dodaj folder do zakładek”, ostatnie foldery. Zakładki, ostatni folder, filtr (tylko do wydruku lub wszystkie pliki), ukryte pliki i sortowanie są w `ui.toml` w folderze konfiguracji (zapisywane pod blokadą magazynu do pliku tymczasowego, który jest przemianowywany).
- **Lista**: nazwa, rozmiar, typ, zmodyfikowano (UTC); kliknięcie nagłówka sortuje (foldery zostają na górze). Domyślnie wyświetlane jest tylko to, co można wydrukować (PDF, PostScript, PCL / PCL XL, PNG, JPEG, TIFF, PWG, URF, tekst); „Wszystkie pliki” pokazuje resztę.
- **Filtr i wyszukiwanie**: pisanie filtruje folder od razu (bez rozróżniania wielkości liter; tekst z `*` lub `?` to wzorzec glob, który musi pasować do całej nazwy, w przeciwnym razie podciąg). Enter lub „Przeszukaj podfoldery” szuka poniżej bieżącego folderu na wątku roboczym: trafienia pojawiają się w trakcie, najbliższe najpierw, do 12 poziomów, 2000 trafień i 20000 folderów; nieczytelne foldery są liczone i pomijane; dowiązania symboliczne nigdy nie są wchodzone, więc pętla ich nie złapie; „Zatrzymaj wyszukiwanie” kończy je i zachowuje to, co znaleziono.
- **Operacje na plikach**: Nowy folder, Zmień nazwę (F2), Kopiuj / Wytnij / Wklej (Ctrl+C / Ctrl+X / Ctrl+V) w przeglądarce, przenoszenie przez przeciągnięcie na wiersz folderu, Usuń, „Pokaż w menedżerze plików”. Długie kopiowania działają na wątku roboczym z paskiem postępu i przyciskiem Anuluj; konflikt nazw pyta Zastąp / Zachowaj oba / Pomiń (i „dla wszystkich”), tak samo zmiana nazwy na nazwę, którą ma inny plik (zmiana nazwy nigdy sama niczego nie zastępuje); usuwanie, kopiowanie i przenoszenie nigdy nie wchodzą w punkt montowania (inny wolumin w folderze): odmawiają z komunikatem; jeden plik z błędem jest zgłaszany, a reszta idzie dalej; dowiązanie jest kopiowane i usuwane jako dowiązanie, potoki, urządzenia i gniazda nigdy nie są otwierane; kopia jest zapisywana pod nazwą tymczasową i przemianowywana, więc anulowane kopiowanie nie zostawia połowy pliku. **Usuwanie jest trwałe i pyta wcześniej: nie ma kosza** (luka celowa: crate `trash` wniosłaby duże drzewo zależności dla integracji z pulpitem; można ją dodać później za bramką łańcucha dostaw).
- **Podgląd** wybranego pliku, tylko gdy jest tani: pierwsze wiersze pliku tekstowego (odczytane 8 KiB), pierwsza strona PDF lub obrazu tym samym rendererem i budżetem czasu co drukowanie (pliki powyżej 32 MiB i wszystko, co nie jest zwykłym plikiem, go nie mają; rozmiar jest sprawdzany przed odczytem, a PDF, którego obrazy lub strumienie wymagałyby więcej niż budżet pamięci podglądu, go nie ma, z podaniem powodu). Pliki PostScript i PCL nie są renderowane.
- **Klawiatura**: Enter otwiera folder lub drukuje zaznaczone pliki, Backspace idzie w górę, Alt+Lewo / Alt+Prawo wstecz i dalej, strzałki, Shift+strzałki, Home/End, Ctrl+A, Delete, F2, F5, Ctrl+Shift+N, Ctrl+F (filtr), Ctrl+L (ścieżka), Esc i wyszukiwanie przez pisanie (pierwsza nazwa zaczynająca się od wpisanego tekstu). Kliknięcie z Ctrl i Shift zaznacza wiele plików. (Zaznaczania gumką jeszcze nie ma.)
- **Nigdy się nie zawiesza**: okno nigdy nie dotyka systemu plików; każde listowanie, wyszukiwanie, podgląd i operacja działa na wątku roboczym. Folder, który nie odpowiada (zawieszony montaż sieciowy), pokazuje „odczyt folderu...”, a ty możesz przejść gdzie indziej; naraz na system plików może czekać najwyżej 12 żądań, potem wątek roboczy to zgłasza; żądanie, które nie wróci w ciągu minuty, jest porzucane (jego miejsce znów jest wolne). Testy budżetu czasu uruchamiają okno na systemie plików, który staje.

**Przeciąganie.** Upuść pliki z menedżera plików na drukarkę z listy: okno drukowania otwiera się z tą drukarką; upuszczone gdziekolwiek indziej trafiają do wybranej drukarki. Zaznaczone pliki z przeglądarki przeciągniesz na drukarkę tak samo. Upuszczony folder najpierw pyta: mówi, ile plików do wydruku zawiera (podfoldery tylko po zaznaczeniu pola), i drukuje te, które potwierdzisz.

**Drukowanie wielu plików.** Zaznaczenie wielu plików i naciśnięcie Drukuj albo upuszczenie wielu otwiera okno drukowania jako partię: opcje dotyczą każdego pliku, plan i podgląd pokazują pierwszy. Naciśnij Drukuj, a na dole pojawi się **kolejka**: jedno zadanie na plik z własnym stanem (czeka, skanowanie, wysyłanie, gotowe, błąd, anulowano), paskiem postępu, informacją „bez zmian” lub „wyrenderowane” i przyciskiem Anuluj; „Anuluj wszystkie” i „Wyczyść zakończone”. Jeden plik z błędem nigdy nie zatrzymuje pozostałych. Pliki idą domyślnie jeden po drugim; „wszystkie naraz” jest dla drukarek IPP (raw 9100, LPD i USB przyjmują jedno zadanie naraz, o cokolwiek poproszono) i wysyła najwyżej `parallel_jobs` plików razem (okno Ustawienia, `settings.toml`, domyślnie 3, najwyżej 8). Ostrzeżenie skanera (zobacz SCANNER.md) jest pokazywane w wierszu pliku z linkiem „szczegóły” i nigdy nie wstrzymuje partii. W trybie ścisłym plik z kodem, którego nie da się sprawdzić, pyta, z opcją „wyślij ten i wszystkie pozostałe pliki partii mimo to”; nazwane polecenia sterujące drukarką są odrzucane dla każdego pliku.

**Wiersz poleceń.** `axross-printer print a.pdf b.ps c.png -P office` drukuje po kolei i wypisuje wiersz wyniku dla każdego pliku oraz podsumowanie. Domyślnie błąd nie zatrzymuje pozostałych (`--continue-on-error`); `--stop-on-error` zatrzymuje po pierwszym błędzie. Kod wyjścia dla wielu plików to 0 (wszystkie przeszły), 1 (co najmniej jeden zawiódł) lub 2 (użycie); dla jednego pliku zachowuje szczegółowe kody powyżej.

## Jak zapada decyzja o zadaniu

**Wyślij bez zmian** ma pierwszeństwo przed wszystkim innym, gdy o to prosisz: `print --as-is` (alias `--raw-file`), pole „Wyślij plik bez zmian (bez konwersji)” w oknie albo ustawienie „Wysyłaj pliki bez zmian, gdy to możliwe” (drukarka może mieć własny wybór; `add NAZWA ADRES --as-is|--render` albo pole na stronie drukarki). Bajty pliku wychodzą bez zmian: nic nie jest renderowane, konwertowane ani opakowywane, niezależnie od formatu. IPP: Print-Job z rozpoznanym formatem (`application/pdf`, `application/postscript`, `application/vnd.hp-PCL`, `image/jpeg`, `image/png`, `image/pwg-raster`, `image/urf`, ... lub `application/octet-stream`); format, którego drukarka nie wymienia, to ostrzeżenie i jest wysyłany mimo to. Raw 9100 i USB: same bajty, nawet jeśli profil drukarki mówi PJL; `--pjl-wrap` dodaje tylko kopertę (UEL, `@PJL JOB`, `EOJ`) z kopiami, drukiem dwustronnym i papierem, nigdy `ENTER LANGUAGE`. LPD: binarny plik danych (`l`) jak zawsze. Opcje wymagające renderowania (skalowanie, `--dpi`, `--format`, orientacja i zakresy stron na drukarkach raw) są ignorowane z ostrzeżeniem; atrybuty zadania IPP (kopie, strony, nośnik, kolor, zakresy stron stosowane przez drukarkę) nadal idą razem; na raw, LPD i USB kopie, druk dwustronny i papier wymagają `--pjl-wrap`. Ustawienie „gdy to możliwe” dotyczy tylko pliku, którego format drukarka przyjmuje; inne pliki są konwertowane jak niżej. `--render` wyłącza ustawienie na jedno uruchomienie. Skaner nadal przegląda plik tak, jak mówią ustawienia skanowania (domyślnie tylko ostrzeżenie). Podgląd w oknie drukowania pokazuje tylko nasze własne renderowanie.

1. **Gotowe dane drukarki** (PostScript, PCL, PCL XL, PWG, URF): przeskanowane (domyślnie tylko ostrzeżenie), potem wysłane, jeśli drukarka je obsługuje, w przeciwnym razie odrzucone.
2. **PDF, a drukarka przyjmuje PDF**: wysyłany nietknięty; opcje stają się atrybutami IPP (`copies`, `sides`, `media`, `print-color-mode`, `page-ranges`, ...).
3. **Obraz lub tekst, a drukarka przyjmuje PDF**: opakowany w PDF (obraz: Flate RGB, najwyżej 300 dpi papieru).
4. **JPEG, a drukarka przyjmuje `image/jpeg`** (bez PDF): wysyłany bez zmian.
5. **W przeciwnym razie renderowany** (hayro dla PDF, `image` dla obrazów) strona po stronie i kodowany: PWG Raster, potem URF, PCLm, PCL XL, PostScript, PCL 5, który drukarka wymienia pierwszy w tej kolejności. Rozdzielczość to najbliższa żądanej z tych, które drukarka ma (300 dpi normalna, 600 wysoka, 150 szkic).
6. Nic nie pasuje: błąd, który wymienia, co drukarka przyjmuje.
7. Przez IPP zadanie jest sprawdzane przez Validate-Job, zanim zostaną wysłane dane; kopie idą tam jako atrybut, a w przypadku raw, LPD i USB do danych.

## Bezpieczeństwo

- **IPPS**: rustls, TLS 1.2/1.3. Drukarki używają certyfikatów z własnym podpisem, więc SHA-256 certyfikatu końcowego jest przypinany przy pierwszym użyciu (jak `known_hosts`); podpis uzgadniania nadal jest weryfikowany. Zmieniony certyfikat to twardy błąd pokazujący oba odciski; wymiana pinu wymaga `--trust-fingerprint` plus `--replace-pin` (wiersz poleceń) lub pola potwierdzenia porównania (okno).
- **Zwykłe `ipp://`** jest odrzucane, chyba że zapisana drukarka ma zgodę; okno ostrzega przed pierwszym bajtem; hasła nigdy nie idą tą drogą.
- **PJL**: można zbudować tylko `JOB` w zakresie zadania, `SET` (kopie, druk dwustronny, papier, rozdzielczość), `ENTER LANGUAGE` i `EOJ`; wartości są sprawdzane; zapytania `INFO` tylko do odczytu. Bez systemu plików, bez `DEFAULT`, bez `INITIALIZE`, bez ustawień, bez trybu eksperta.
- **Pliki przekazywane dalej** są skanowane (cały plik, każdy segment UEL w swoim języku; PDF też) i dzielone na dwie klasy. *Sterowanie*: PJL spoza listy dozwolonych, nazwane operacje PostScript na dysku i parametrach systemowych drukarki (`setsystemparams`, `startjob`, `deletefile`, `%disk` ...), polecenia PCL zmieniające trwały stan. *Kod dynamiczny*: PostScript, który buduje lub wyszukuje kod w trakcie działania (obliczone operatory, przeglądanie `dictstack` i `systemdict`, zmieniane procedury, `stopped` na obliczonych obiektach, tokeny binarne, nieznany język opisu strony). **Domyślnie oba są tylko ostrzeżeniem** (wiersze na stderr w wierszu poleceń, baner z „szczegółami” w oknie), a plik jest wysyłany. `--no-scan-warnings` (lub ustawienie `scan_warnings = false` w `settings.toml`) wyłącza skanowanie i ostrzeżenia. Opcjonalny tryb ścisły (`--strict-scan`, `strict_scan = true` lub pole w Ustawieniach) przywraca dawną zasadę: sterowanie jest odrzucane, chyba że z `--allow-printer-control` (tylko wiersz poleceń), kod dynamiczny wymaga `--allow-dynamic-ps` lub okna potwierdzenia; poza trybem ścisłym te dwie opcje są przyjmowane i nic nie robią. Znane idiomy sterowników w dokumencie DSC przechodzą. Heurystyczna zapora, nie piaskownica, a zgoda oznacza, że drukarka wykonuje plik: [SCANNER.md](SCANNER.md).
- **Wrogie drukarki i pliki**: każdy parser (IPP, nagłówek i porcje HTTP, SNMP BER, PJL, identyfikator urządzenia) ma limity rozmiaru, głębokości i liczby i jest testowany mutacyjnie; tekst z sieci jest oczyszczany ze znaków sterujących; renderowanie PDF ma budżet czasu i pamięci na własnym wątku.
- Dane logowania: z pliku, stdin lub środowiska, nigdy w argv, nigdy w logu. Bez telemetrii.

## Stan elementów

- IPP: Get-Printer-Attributes, Print-Job, Validate-Job, Get-Jobs, Get-Job-Attributes, Cancel-Job, Identify-Printer; 2.0 z powrotem do 1.1; uwierzytelnianie Basic tylko przez TLS.
- Raw 9100 z łagodnym zamknięciem, kopertą PJL i stanem; LPD z plikiem sterującym, prawdziwym rozmiarem danych i zastrzeżonym portem źródłowym tylko wtedy, gdy drukarka na tym nalega, a proces może go związać.
- SNMP v2c z powrotem do v1 (własny BER): materiały, interpretery i licznik stron z Printer-MIB; stan z Host Resources.

## Co jest sprawdzone

- Testy automatyczne przechodzą w CI w Linuksie, Windows i macOS (kilka dotyczy tylko jednego systemu i gdzie indziej jest pomijanych). W Linuksie CI drukuje też na `ippeveprinter`, programowej drukarce CUPS. Nic z tego nie jest prawdziwą drukarką.
- Sprawdzone tutaj: IPP, HTTP, przypinanie TLS, 9100, PJL, LPD, SNMP, łączenie mDNS, planista, skaner, renderery, przebiegi okna i budżety przeciw zawieszeniom, wszystko na fałszywych drukarkach w pętli zwrotnej (crate testkit nie jest dostarczana).
- **PWG Raster i URF są identyczne bajt w bajt z plikami zapisanymi przez CUPS** (układ nagłówka, kodowanie wierszy; zobacz `crates/axross-printer-raster/tests`). Stałe PWG pochodzą z `cups/raster-stream.c`.
- Wyjście PCLm daje się ponownie wyrenderować przez hayro; znaczniki PCL XL pochodzą z tablic PCLParaphernalia w domenie publicznej. **PCLm, PCL XL, PCL 5 i PostScript są eksperymentalne**: sprawdzone własnymi czytnikami i niezależnym dekoderem napisanym według specyfikacji (`scripts/xcheck/xcheck.py`, biblioteka standardowa Pythona), nigdy z Ghostscriptem ani drukarką.
- **Niesprawdzone**: **jakakolwiek prawdziwa drukarka** (sieciowa IPP/AirPrint, raw 9100/PJL, LPD, USB; żadnej nie użyto); kod `usbprint` dla Windows i nusb w macOS z urządzeniem (CI tylko je buduje i uruchamia testy niewymagające sprzętu); mDNS w prawdziwej sieci w Windows i macOS; okno i wiersz poleceń używane ręcznie w Windows i macOS; OID-y SNMP względem RFC 3805 (serwer RFC był nieosiągalny); PCL XL JPEG/RLE (niezaimplementowane: surowe wiersze); kolor PCL 5 (niezaimplementowany: czerń i biel).
- Znane ograniczenia: brak tablicy dziwactw, brak wykrywania WSD, brak IPP-USB, brak SMB, brak listy zadań po stronie drukarki dla raw/LPD/USB, drukarek hostowych (GDI/SPL/ZjStream) nie da się obsłużyć.

## Rozwój

- `cargo test --workspace`; `cargo clippy --workspace --all-targets -- -D warnings`; `cargo fmt --check`.
- Katalogi języków: `crates/axross-printer-core/i18n/{de,en,pl,es}.tsv`, sprawdzane przez `scripts/kit/check_catalogs.py` (wszystkie cztery kompletne, te same symbole zastępcze, formy liczby mnogiej) i przez testy (glify w dołączonych czcionkach, brak wpisanych na stałe tekstów w oknie, okno mieści się w każdym języku). Nowe teksty zawsze idą przez `t!`.
- Obrazy: `AXP_SCREENSHOTS=docs/screenshots cargo test -p axross-printer-gui screenshots -- --ignored` (rasteryzator programowy, bez GPU); `AXP_SCREENSHOTS_CHECK=docs/screenshots` porównuje.
- `AXP_REF_URF=/ścieżka/urf_test_file_4pg.urf cargo test -p axross-printer-raster -- --ignored` sprawdza URF względem 17-megabajtowego pliku wzorcowego libcupsfilters.
- Łańcuch dostaw: `security/` (bramka cargo axross, jeden sprawdzony wpis na crate, minimalny wiek 14 dni); `kit.lock` przypina wspólne moduły `diag`, `desktop-entry` i `i18n`.
- Ikony: `crates/axross-printer-gui/packaging/icons` (generowane przez `make_icons.py` z axross-shared).
