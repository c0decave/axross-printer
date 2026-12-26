# axross-printer

Print **directly to the printer**: IPP/IPPS (AirPrint, IPP Everywhere), raw port 9100 with PJL, LPD and USB. No CUPS, no Windows spooler. Linux, macOS and Windows, as a CLI and an egui GUI that share one engine.

**Status: before the first release (0.1.0).** Built and tested against fake printers on loopback and against reference files written by CUPS; **not yet run on real printers, and the Windows and macOS code is not yet run at all** (see [what is verified](docs/README-full.md#what-is-verified)).

![The printer list, status, supplies and the queue](docs/screenshots/main-dark.png)

| Print dialog with preview | Add a printer (plain ipp:// warning) | Certificate question |
|---|---|---|
| ![Print](docs/screenshots/print-dark.png) | ![Add](docs/screenshots/add-dark.png) | ![Trust](docs/screenshots/trust-dark.png) |

(Dark is the default; there is a light mode too: [main](docs/screenshots/main-light.png), [print](docs/screenshots/print-light.png). CI renders these without a GPU and checks the committed ones are current.)

## Why

1. **Direct**: talks IPP, raw 9100, LPD and USB itself; nothing to install or configure in the OS.
2. **PDF straight through** when the printer takes PDF, so you keep the printer's own quality.
3. **Our own renderers and encoders** (PWG Raster and Apple URF, byte-exact against CUPS; PCLm, PCL XL, PCL 5 and PostScript are **experimental**: checked against independent decoders, not yet on real printers) when it does not: pure Rust, no Ghostscript, no GPL.
4. **Never guesses a printer's language**: raw, LPD and USB printers get a profile, found by PJL, SNMP or the USB Device ID, or set by you.
5. **IPPS by default, with certificate pinning** (trust on first use): you see the fingerprint, a changed certificate is a hard error. Plain `ipp://` only per printer, with a warning.
6. **Status you can read**: state, reasons, supplies, page count, job queue, cancel, identify (IPP, SNMP Printer-MIB, PJL).
7. **Discovery**: mDNS/DNS-SD, an opt-in subnet probe, USB printers.
8. **Careful by construction**: PJL is a typed builder (no file system or settings commands); ready-made PS/PCL files (and PDFs sent as they are) are scanned as a heuristic guard, not a sandbox, and refused when they contain printer control or can hide code, unless you say so ([docs/SCANNER.md](docs/SCANNER.md)).
9. **Never freezes**: every socket, USB handle and render runs on a worker with a time budget and a cancel; tested against printers that accept and then stall.
10. **No telemetry, no listening sockets**: the only traffic is to printers you name or find on the local link.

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
axross-printer print report.pdf -P labels --dry-run           # what would be sent, nothing sent
axross-printer jobs -P office                 # the printer's queue;  cancel -P office 12
axross-printer gui                            # the window (from a terminal it goes to the background; -F keeps it)
```

More: **[the full README](docs/README-full.md)**, the [design](docs/DESIGN.md), the [USB notes](docs/USB.md).

## Licence

Apache-2.0, see [LICENSE](LICENSE).
