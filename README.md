**English** | [Deutsch](README_de.md) | [Polski](README_pl.md) | [Español](README_es.md)

# axross-printer

Print **directly to the printer**: IPP/IPPS (AirPrint, IPP Everywhere), raw port 9100 with PJL, LPD and USB. No CUPS, no Windows spooler. Linux, macOS and Windows, as a CLI and an egui GUI that share one engine.

**Status: 0.1.0, the first release. Not yet tested on real printers.** The automated tests pass on Linux, Windows and macOS in CI, against fake printers on loopback and reference files written by CUPS; **no real printer has been used** (network, raw 9100, USB), and the programs have not been tried by hand on Windows or macOS (see [what is verified](docs/README-full.md#what-is-verified)).

![The printer list, status, supplies and the queue](docs/screenshots/main-dark.png)

More languages: [German](docs/screenshots/main-dark-de.png), [Polish](docs/screenshots/main-dark-pl.png), [Spanish](docs/screenshots/main-dark-es.png); the settings: [English](docs/screenshots/settings-dark.png), [German](docs/screenshots/settings-dark-de.png), [Polish](docs/screenshots/settings-dark-pl.png), [Spanish](docs/screenshots/settings-dark-es.png).

| Print dialog with preview | Add a printer (plain ipp:// warning) | Certificate question |
|---|---|---|
| ![Print](docs/screenshots/print-dark.png) | ![Add](docs/screenshots/add-dark.png) | ![Trust](docs/screenshots/trust-dark.png) |

| File browser with search and preview | Printing several files: the queue |
|---|---|
| ![Files](docs/screenshots/files-dark.png) | ![Queue](docs/screenshots/batch-dark.png) |

(Dark is the default; there is a light mode too: [main](docs/screenshots/main-light.png), [print](docs/screenshots/print-light.png), [files](docs/screenshots/files-light.png), [queue](docs/screenshots/batch-light.png). CI renders these without a GPU and checks the committed ones are current.)

## Why

1. **Direct**: talks IPP, raw 9100, LPD and USB itself; nothing to install or configure in the OS.
2. **PDF straight through** when the printer takes PDF, so you keep the printer's own quality.
3. **Our own renderers and encoders** (PWG Raster and Apple URF, byte-exact against CUPS; PCLm, PCL XL, PCL 5 and PostScript are **experimental**: checked against independent decoders, not yet on real printers) when it does not: pure Rust, no Ghostscript, no GPL.
4. **Never guesses a printer's language**: raw, LPD and USB printers get a profile, found by PJL, SNMP or the USB Device ID, or set by you.
5. **IPPS by default, with certificate pinning** (trust on first use): you see the fingerprint, a changed certificate is a hard error. Plain `ipp://` only per printer, with a warning.
6. **Status you can read**: state, reasons, supplies, page count, job queue, cancel, identify (IPP, SNMP Printer-MIB, PJL).
7. **Discovery**: mDNS/DNS-SD, an opt-in subnet probe, USB printers.
8. **Careful by construction**: PJL is a typed builder (no file system or settings commands); ready-made PS/PCL files (and PDFs sent as they are) are scanned, and the scan is a heuristic guard, not a sandbox: named printer-control operations (PJL file system, `setsystemparams`, the printer's disk) and PostScript that builds code while it runs are a **warning** with the reasons, and the file is sent: nothing is blocked by default. The warning can be switched off in the settings (then nothing is scanned), and an opt-in strict mode (`--strict-scan`, a setting) restores the refusals ([docs/SCANNER.md](docs/SCANNER.md)).
9. **Never freezes**: every socket, USB handle and render runs on a worker with a time budget and a cancel; tested against printers that accept and then stall.
10. **Send it as it is when you want**: `--as-is` (or the box, or a setting) sends the file's bytes unchanged, no rendering, no conversion, no wrapper; options that need rendering are ignored with a warning.
11. **A file browser made for printing**: places, bookmarks, search in subfolders (never blocks, can be stopped), copy/move/rename/delete, a preview of the first page; drop files on a printer, or select many and print them as a batch: one job per file in a queue where one failure never stops the others.
12. **Looks for a better protocol, never switches behind your back**: after a successful connection the tool checks (in the background, bounded, at most once a day) whether the *same* printer, proven by its UUID, serial number or MAC and never by the address alone, also speaks IPPS or another better protocol, and suggests it: an `info:` line, a notice in the window with Switch / Not now / Never. The old address stays as a fallback; a new certificate still goes through the trust question; plain `ipp://` is only mentioned.
13. **No telemetry, no server**: nothing waits for connections; only while it looks for printers does it listen for their mDNS answers (UDP 5353, local link; a firewall may ask). The only traffic is to printers you name or find on the local link - and, only if you turn it on or ask for it, one request a day to GitHub for new releases (signed; off by default).
14. **Four languages**: German, English, Polish and Spanish, in the window, on the command line (`--help` included) and in the documentation. The system language decides (German if it is none of the four); `--lang xx`, else `AXROSS_LANG`, else the settings override it (in this order), and the settings switch at once.

### Sending a ready-made `.ps`, `.pcl` or `.prn` file

The scanner is honest about what it can do: PostScript is a programming language, so it cannot prove a file harmless. What it **does** reliably: it finds named device operations in the text, and PJL outside an allow-list. What it **cannot** do: see through a program that computes what it runs. Such a file gets a clear warning with the reasons and is sent (the default; strict mode, opt-in, refuses instead, and then you decide per file). Many drivers write files like this, so it is not proof of an attack; sending one still means the printer runs the file's code. Printing a PDF or an image never has the problem. Details, what is verified and the limits: [docs/SCANNER.md](docs/SCANNER.md).

## Quickstart

From source (Rust 1.95 or newer):

```sh
cargo build --release                         # target/release/axross-printer and axross-printer-gui

axross-printer discover                       # printers on this network (mDNS); --usb, --subnet 192.168.1.0/24
axross-printer add office ipps://printer.local/ipp/print      # asks you to confirm the certificate
axross-printer add labels socket://10.0.0.7 --language pclxl  # raw 9100: say what it speaks (or let `add` ask the printer)
axross-printer status -P office               # state, supplies, page count
axross-printer print report.pdf -P office -n 2 --duplex long --pages 1-3
axross-printer print photo.jpg -P office --media letter --scale fill
axross-printer print job.ps -P labels --as-is                 # the file's bytes, nothing rendered or converted
axross-printer print report.pdf -P labels --dry-run           # what would be sent, nothing sent
axross-printer print a.pdf b.ps c.png -P office               # in order, a result per file, exit 0 = all went, 1 = one failed
axross-printer upgrade -P labels --check      # does the same printer also speak IPPS? (--to ipps switches, --revert goes back)
axross-printer jobs -P office                 # the printer's queue;  cancel -P office 12
axross-printer gui --lang en                  # the window (from a terminal it goes to the background; -F keeps it)
```

More: **[the full README](docs/README-full.md)** ([Deutsch](docs/README-full_de.md), [Polski](docs/README-full_pl.md), [Español](docs/README-full_es.md)), the [design](docs/DESIGN.md), the [USB notes](docs/USB.md).

## Licence

Apache-2.0, see [LICENSE](LICENSE).
