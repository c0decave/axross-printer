**English** | [Deutsch](README-full_de.md) | [Polski](README-full_pl.md) | [Español](README-full_es.md)

# axross-printer: the full README

[Short README](../README.md) ([Deutsch](../README_de.md), [Polski](../README_pl.md), [Español](../README_es.md)) · [Design](DESIGN.md) · [USB](USB.md) · [Changelog](../CHANGELOG.md)

## What it is

- A tool that sends print jobs **directly** to a printer: IPP/IPPS, raw 9100 (AppSocket) with PJL, LPD (RFC 1179), USB.
- One engine, two front ends: `axross-printer` (CLI) and `axross-printer-gui` (egui). Every GUI action has a CLI equivalent.
- Pure Rust, no print system, no async runtime, no C library. Apache-2.0.
- Printing and read-only status only. No scanning, no fax, no printer configuration, no firmware.

## Platforms

| | Linux | macOS | Windows |
|---|---|---|---|
| IPP/IPPS, raw 9100, LPD, mDNS, SNMP | built and tested | tests pass in CI, not run by hand | tests pass in CI, not run by hand |
| USB | `/dev/usb/lp*` or nusb | nusb (builds in CI, no device tried: unverified) | `usbprint` (builds in CI, no device tried: unverified) |
| GUI | X11 and Wayland | yes | yes |

## Install

- `cargo build --release` gives `target/release/axross-printer` and `axross-printer-gui`.
- `axross-printer-gui --install-desktop-entry` adds the application-menu entry (icon, app id `io.github.c0decave.axross-printer`); `--remove-desktop-entry` removes exactly what it wrote.
- Release files (from 0.1.0, on the GitHub releases page): the programs alone for Linux, macOS and Windows, archives with both, an AppImage and a DMG of the window; see [RELEASING.md](RELEASING.md). Distribution packages build with `--no-default-features --features system-certs` (no update check; the package manager updates).
- The macOS programs and the app are not signed by Apple and not notarised: Gatekeeper asks you to allow them once (System Settings › Privacy & Security › Open Anyway). The signature the updates check is the maintainer's own and does not depend on it.
- **Quit**: the Quit button, Ctrl+Q (Cmd+Q on macOS) and the window's close button all do the same; while print jobs are running or waiting the window asks first: keep waiting, cancel the jobs and quit, or quit anyway. A queued job is never lost without that question; a SIGTERM/SIGINT, the macOS Dock's Quit or "quit anyway" end the program without it, but then the unfinished jobs are named in the log (warn) and the next start says which ones were interrupted (and lists them in the history).
- **Updates**: off by default - nothing is asked of GitHub. About › Updates: *Say when one is out* (one request a day) or *Download and install by themselves* (never a restart); *Check for updates…* asks once. `axross-printer update [--check]` does the same on the command line, only when you run it. A release is taken only when its `SHA256SUMS` carries a valid signature of the release key built into the program, and the file's SHA-256 and a run of the new program (`--self-test`) agree; the old program is kept as `<name>.previous` (the window removes it once the new one has run for a minute). `AXROSS_PRINTER_NO_UPDATE_CHECK=1` keeps the checks in the background off. The Flatpak and a Scoop install are never replaced: the program says how to update it there.

## Printers

- Address forms: `ipps://host[:631]/ipp/print`, `ipp://...` (per-printer opt-in), `socket://host[:9100]`, `lpd://host/queue`, `usb://Make/Model?serial=...`.
- `-P` takes a saved name or an address.
- Saved printers: `printers.toml` in `~/.config/axross-printer` (`%APPDATA%` on Windows, `~/Library/Application Support` on macOS), no secrets in it.
- A printer's **profile** (raw, LPD, USB): `language` (`pclxl`, `pcl`, `ps`, `pdf`, `pwg`, `urf`), `dpi`, `color`, `duplex`, `paper`, `pjl`, `snmp`.
- `add` without `--language` asks the printer (PJL `INFO CONFIG`, SNMP interpreter table, USB Device ID), says where the answer came from, and prefers PCL XL, then PostScript, then PCL 5. If the printer says nothing it stops: **the tool never guesses**.
- `known_printers.toml` holds the certificate pins (SHA-256 of the leaf certificate, per `host:port`).

## Commands

- `discover [--timeout S] [--subnet CIDR] [--usb] [--json]`: mDNS (`_ipps._tcp`, `_ipp._tcp`, `_pdl-datastream._tcp`, `_printer._tcp`), the opt-in probe of 631/9100/515 in a private /22 to /30, USB.
- `add NAME ADDRESS [--language L] [--queue Q] [--dpi N] [--paper P] [--mono] [--duplex] [--pjl|--no-pjl] [--allow-plain-ipp] [--no-snmp] [--no-check]`, `add NAME --usb [N]`, `remove`, `printers`.
- `info -P P`: model, formats, resolutions, media, sides, what the printer speaks and how that is known; `status -P P`: state, reasons, message, supplies, page count.
- `print FILE... -P P` with `-n/--copies`, `--duplex long|short|off`, `--media`, `--color|--gray|--mono`, `--quality`, `--pages 1-3,7`, `--orientation`, `--scale fit|fill|none`, `--dpi`, `--format`, `--title`, `--hide-name`, `--wait`, `--as-is` / `--raw-file`, `--pjl-wrap`, `--render`, `--no-scan-warnings`, `--strict-scan`.
- `print --dry-run` shows the plan (and the printer's Validate-Job answer); `--save FILE` writes the converted data; `--offline LANG --save FILE` converts without a printer.
- `jobs -P P [--all]`, `cancel -P P ID`, `identify -P P`, `trust -P P [--remove]`, `history [--clear]`, `gui`.
- Connection options: `--timeout`, `--trust-fingerprint SHA256:..`, `--replace-pin`, `--insecure-tls`, `--allow-plain-ipp`, `--user` with `--password-file`/`--password-stdin`/`AXROSS_PRINTER_PASSWORD`, `--community`, `--json`, `--debug`.
- Exit codes: 0 ok, 1 local error, 2 usage, 3 printer unreachable, 4 printer refused, 5 certificate trust, 6 conversion failed or refused.
- The GUI started from a terminal goes to the background (`-F`, `--foreground` or `--debug` keep it there).

## A better protocol of the same printer

After every successful connection (`add`, `print`, `status`, `info`, the window's refresh) the tool looks, on a worker and within a few seconds, whether the **same device** also speaks something better, and **suggests** it. It never delays or blocks a job: the CLI asks after the job's result is shown, the window asks on a worker.

- **What is asked**: IPPS (631, then 443 with `/ipp/print`; Get-Printer-Attributes only, with the certificate pin), plain IPP (631, read-only), raw 9100 (a bare connect; PJL `INFO ID` only when the printer's profile says it speaks PJL), LPD 515 (a bare connect, no job), the DNS-SD records discovery already found, SNMP (Printer-MIB serial and MAC) when the printer has SNMP on. No credential is ever sent to a probed endpoint.
- **Same device, proven**: by `printer-uuid` (IPP), the DNS-SD UUID, the serial number (IPP Device ID, PJL, SNMP, USB Device ID) or the MAC. Both sides must have an identifier of the same kind and it must agree; one that disagrees (a different UUID on the other port) rules the endpoint out. The address alone is never a proof. A USB printer that is also on the network is shown when its serial matches a network printer's; USB is never pushed to switch.
- **Ranking**: IPPS (encrypted, full status, format negotiation, supplies) over IPP over 9100 with PJL over LPD. Plain `ipp://` is an opt-in per printer, so it is only suggested for a printer that already uses something worse **and** was saved with `--allow-plain-ipp`; otherwise it is mentioned as "available, unencrypted".
- **A suggestion**: CLI `info:` line on stderr; `axross-printer upgrade -P NAME [--to ipps|ipp|raw] [--check] [--revert] [--never] [--probe|--no-probe]`; in the window a notice on the printer with **Switch**, **Not now** (a week) and **Never for this printer**, and **Switch back** after a switch. A switch keeps the old profile as the printer's `fallback` (one level), checks the identity again over the new endpoint and pins its certificate only after that. A certificate seen for the first time goes through the usual trust question.
- **Setting**: `auto_upgrade_ipps` in `settings.toml` (the Settings window: "Automatically switch to IPPS when the same printer offers it"), **off by default**. On: a proven IPPS endpoint with a pinned certificate is taken at once; a new certificate is still confirmed by you, plain IPP is never chosen this way.
- **Cached and bounded**: the answer is kept in `alternatives.toml` and used for a day; it is asked again when the address changed or after a failed connection. Every endpoint has short time limits and the whole probe five seconds. `no_probe` ("look for better protocols" off, `add --no-probe`, `upgrade --no-probe`) and "Never" send no probe traffic at all; `--no-upgrade-check` skips it for one run.
- Not automatic: going back to the fallback after a failed job (`upgrade --revert` / "Switch back" do it on request).

## File browser, drag and drop, batches

The GUI's **Files** tab is a small file manager that knows what a printer can take.

- **Navigation**: Back, Forward, Up, Home, Reload; an editable path bar (`~` is your home folder); places (Home, Desktop, Documents, Downloads, mounted volumes), bookmarks you add with "Bookmark folder", recent folders. Bookmarks, the last folder, the filter (printable only or all files), hidden files and the sort are kept in `ui.toml` of the configuration folder (written under the store's lock, to a temporary file that is renamed).
- **List**: name, size, type, modified (UTC); click a header to sort (folders stay first). By default only what can be printed is listed (PDF, PostScript, PCL / PCL XL, PNG, JPEG, TIFF, PWG, URF, text); "All files" shows the rest.
- **Filter and search**: typing filters the folder at once (case-insensitive; a text with `*` or `?` is a glob that must match the whole name, otherwise a substring). Enter, or "Search subfolders", searches below the current folder on a worker: hits appear while it runs, nearest first, up to 12 levels, 2000 hits and 20000 folders; unreadable folders are counted and skipped; symbolic links are never entered, so a link loop cannot trap it; "Stop search" ends it and keeps what was found.
- **File operations**: New folder, Rename (F2), Copy / Cut / Paste (Ctrl+C / Ctrl+X / Ctrl+V) inside the browser, move by dragging onto a folder row, Delete, "Show in file manager". Long copies run on a worker with a progress bar and Cancel; a name conflict asks Replace / Keep both / Skip (and "for all"), and so does a Rename onto a name that a different file has (a rename never replaces on its own); Delete, copy and move never go into a mount point (another volume inside the folder): they refuse with a message; one file failing is reported and the rest goes on; a link is copied and deleted as the link itself, pipes, devices and sockets are never opened; a copy is written to a temporary name and renamed, so a cancelled copy leaves no half file. **Delete is permanent and asks first: there is no trash** (a gap on purpose: the `trash` crate would add a large dependency tree for desktop integration; it can be added behind the supply-chain gate later).
- **Preview** of the selected file, only when it is cheap: the first lines of a text file (8 KiB read), the first page of a PDF or picture through the same renderer and time budget as printing (files over 32 MiB and anything that is not a plain file get none; the size is looked at before the file is read, and a PDF whose images or streams would need more than the preview's memory budget gets none, with the reason). PostScript and PCL files are not rendered.
- **Keyboard**: Enter opens a folder or prints the selected files, Backspace goes up, Alt+Left / Alt+Right back and forward, arrows, Shift+arrows, Home/End, Ctrl+A, Delete, F2, F5, Ctrl+Shift+N, Ctrl+F (filter), Ctrl+L (path), Esc, and type-ahead (the first name that starts with what you type). Ctrl- and Shift-click select several files. (A rubber band selection is not there yet.)
- **Never freezes**: the window never touches the file system; every listing, search, preview and operation runs on a worker thread. A folder that does not answer (a stalled network mount) shows "reading the folder..." and you can go elsewhere; at most 12 requests may wait on the file system at once, then the worker says so; a request that does not come back within a minute is given up (its place is free again). Time-budget tests run the window against a file system that stalls.

**Drag and drop.** Drop files from your file manager onto a printer in the list: the print dialog opens with that printer; dropped anywhere else they go to the selected printer. Drag the selected files from the browser onto a printer the same way. A dropped folder asks first: it says how many printable files it holds (not looking into subfolders unless you tick the box) and prints those you confirm.

**Printing several files.** Selecting several files and pressing Print, or dropping several, opens the print dialog as a batch: the options apply to every file, the plan and the preview show the first. Press Print and the **queue** appears at the bottom: one job per file with its own state (waiting, scanning, sending, done, failed, cancelled), a progress bar, whether it went "as is" or "rendered", and Cancel; "Cancel all" and "Clear finished". One file failing never stops the others. Files go one after the other by default; "all at once" is for IPP printers (raw 9100, LPD and USB take one job at a time, whatever was asked) and sends at most `parallel_jobs` files together (Settings window, `settings.toml`, default 3, at most 8). A scan warning (see SCANNER.md) is shown in the file's own row with a "details" link and never pauses the batch. In strict mode a file with code that cannot be checked asks, with "send this and all remaining files of the batch anyway"; named printer-control operations are refused for every file.

**CLI.** `axross-printer print a.pdf b.ps c.png -P office` prints in order and prints a result line per file and a summary. By default a failure does not stop the rest (`--continue-on-error`); `--stop-on-error` stops after the first failure. The exit code for several files is 0 (all went), 1 (at least one failed) or 2 (usage); for one file it keeps the specific codes below.

## How a job is decided

**Send as it is** comes before all of this when you ask for it: `print --as-is` (alias `--raw-file`), the GUI's "Send file as it is (no conversion)" box, or the setting "Always send files as they are when possible" (a printer can have its own choice; `add NAME ADDRESS --as-is|--render`, or the box on the printer's page). The file's bytes go out unchanged: nothing is rendered, converted or wrapped, whatever the format. IPP: Print-Job with the sniffed format (`application/pdf`, `application/postscript`, `application/vnd.hp-PCL`, `image/jpeg`, `image/png`, `image/pwg-raster`, `image/urf`, ... or `application/octet-stream`); a format the printer does not list is a warning and is sent anyway. Raw 9100 and USB: the bytes only, even if the printer's profile says PJL; `--pjl-wrap` adds only the envelope (UEL, `@PJL JOB`, `EOJ`) with copies, duplex and paper, never `ENTER LANGUAGE`. LPD: the binary (`l`) data file as always. Options that would need rendering (scaling, `--dpi`, `--format`, orientation and page ranges on raw printers) are ignored with a warning; IPP job attributes (copies, sides, media, colour, page ranges the printer applies) still go along; on raw, LPD and USB copies, duplex and paper need `--pjl-wrap`. The setting "when possible" applies only to a file whose format the printer takes; other files are converted as below. `--render` turns the setting off for one run. The scanner still looks at the file as the scan settings say (warn only by default). The preview of the print dialog shows only our own rendering.

1. **Ready-made printer data** (PostScript, PCL, PCL XL, PWG, URF): scanned (warning only, by default), then sent if the printer speaks it, refused if not.
2. **PDF and the printer takes PDF**: sent untouched; options become IPP attributes (`copies`, `sides`, `media`, `print-color-mode`, `page-ranges`, ...).
3. **Image or text and the printer takes PDF**: wrapped into a PDF (image: Flate RGB, at most 300 dpi of the paper).
4. **JPEG and the printer takes `image/jpeg`** (no PDF): sent as is.
5. **Otherwise rendered** (hayro for PDF, `image` for pictures) one page at a time and encoded: PWG Raster, then URF, PCLm, PCL XL, PostScript, PCL 5, whichever the printer lists first in that order. Resolution is the printer's closest to what you asked (300 dpi normal, 600 high, 150 draft).
6. Nothing fits: an error that lists what the printer accepts.
7. Over IPP the job is checked with Validate-Job before any data is sent; copies go as an attribute there and into the data for raw, LPD and USB.

## Security

- **IPPS**: rustls, TLS 1.2/1.3. Printers use self-signed certificates, so the leaf certificate's SHA-256 is pinned on first use (like `known_hosts`); the handshake signature is still verified. A changed certificate is a hard error showing both fingerprints; replacing a pin takes `--trust-fingerprint` plus `--replace-pin` (CLI) or the "I compared" checkbox (GUI).
- **Plain `ipp://`** is refused unless the saved printer has the opt-in; the GUI warns before the first byte; passwords are never sent over it.
- **PJL**: only job-scope `JOB`, `SET` (copies, duplex, paper, resolution), `ENTER LANGUAGE`, `EOJ` can be built; values are validated; read-only `INFO` queries. No file system, no `DEFAULT`, no `INITIALIZE`, no settings, no expert mode.
- **Passthrough files** are scanned (the whole file, each UEL segment in its language; PDFs too) and sorted into two classes. *Control*: PJL outside the allow-list, named PostScript operations on the printer's disk and system parameters (`setsystemparams`, `startjob`, `deletefile`, `%disk` ...), PCL commands that change permanent state. *Dynamic code*: PostScript that builds or looks up code while it runs (computed operators, `dictstack` and `systemdict` walks, patched procedures, `stopped` on computed objects, binary tokens, an unknown page language). **By default both are only a warning** (stderr lines in the CLI, a banner with "details" in the GUI) and the file is sent. `--no-scan-warnings` (or the setting, `scan_warnings = false` in `settings.toml`) turns the scan and the warnings off. The opt-in strict mode (`--strict-scan`, `strict_scan = true`, or the checkbox in the GUI's Settings) restores the old policy: control is refused unless `--allow-printer-control` (CLI only), dynamic code needs `--allow-dynamic-ps` or the confirmation dialog; outside strict mode these two options are accepted and do nothing. Well-known driver idioms in a DSC document pass. A heuristic guard, not a sandbox, and an override means the printer runs the file: [SCANNER.md](SCANNER.md).
- **Hostile printers and files**: every parser (IPP, HTTP head and chunks, SNMP BER, PJL, Device ID) has size, depth and count limits and is mutation-tested; text from the network is stripped of control characters; PDF rendering has a time and memory budget on its own thread.
- Credentials: from a file, stdin or the environment, never argv, never logged. No telemetry.

## Status of the pieces

- IPP: Get-Printer-Attributes, Print-Job, Validate-Job, Get-Jobs, Get-Job-Attributes, Cancel-Job, Identify-Printer; 2.0 with a fall back to 1.1; Basic auth over TLS only.
- Raw 9100 with graceful close, PJL job wrapper and status; LPD with the control file, the real data size and a reserved source port only when the printer insists and the process may bind it.
- SNMP v2c with a v1 fall back (own BER): Printer-MIB supplies, interpreters, page count; Host Resources state.

## What is verified

- The automated tests pass on Linux, Windows and macOS in CI (a few are for one system only and are skipped elsewhere). On Linux, CI also prints to `ippeveprinter`, CUPS's software printer. None of this is a real printer.
- Verified here: the IPP, HTTP, TLS pinning, 9100, PJL, LPD, SNMP, mDNS merge, planner, scanner, renderers, GUI flows and the no-freeze budgets, all against fakes on loopback (the testkit crate is not shipped).
- **PWG Raster and URF are byte-identical to files CUPS wrote** (header layout, row coding; see `crates/axross-printer-raster/tests`). The PWG constants come from `cups/raster-stream.c`.
- PCLm output renders back through hayro; PCL XL tags come from the public-domain PCLParaphernalia tables. **PCLm, PCL XL, PCL 5 and PostScript are experimental**: they are checked against our own readers and against an independent decoder written from the specifications (`scripts/xcheck/xcheck.py`, standard library Python: pixels, PCLm file layout, PCL 5 grammar, PCL XL stream grammar, Python's own ASCII85), never against Ghostscript or a printer (no `make`/autoconf in the build sandbox to build ghostpdl; its AGPL licence would only be a test-tool matter).
- **Not verified**: **any real printer** (network IPP/AirPrint, raw 9100/PJL, LPD, USB; none was used); the Windows `usbprint` code and nusb on macOS with a device (CI only builds them and runs the tests that need no hardware); mDNS on a real network on Windows and macOS; the window and the command line used by hand on Windows and macOS; SNMP OIDs against RFC 3805 (the RFC host was not reachable); PCL XL JPEG/RLE (not implemented: raw rows); PCL 5 colour (not implemented: black and white).
- Known limits: no quirks table, no WSD discovery, no IPP-USB, no SMB, no printer-side job list for raw/LPD/USB, GDI/SPL/ZjStream host-based printers cannot be driven.

## Development

- `cargo test --workspace`; `cargo clippy --workspace --all-targets -- -D warnings`; `cargo fmt --check`.
- Screenshots: `AXP_SCREENSHOTS=docs/screenshots cargo test -p axross-printer-gui screenshots -- --ignored` (software rasterizer, no GPU); `AXP_SCREENSHOTS_CHECK=docs/screenshots` compares.
- `AXP_REF_URF=/path/urf_test_file_4pg.urf cargo test -p axross-printer-raster -- --ignored` checks URF against libcupsfilters' 17 MB reference file.
- Supply chain: `security/` (the axross cargo gate, one reviewed entry per crate, 14-day minimum age); `kit.lock` pins the shared `diag` and `desktop-entry` modules.
- Icons: `crates/axross-printer-gui/packaging/icons` (generated by axross-shared `make_icons.py`).
