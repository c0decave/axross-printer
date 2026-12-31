# Changelog

axross-printer prints directly to network and USB printers.

How it was built, in detail: [development history](docs/HISTORY.md).

## 0.1.1 - 2026-12-31

### Changed
- The language of the texts is chosen in this order: `--lang`, then `AXROSS_LANG`, then the setting, then the
  system's language, else German. Before, the setting went before `AXROSS_LANG`.
- The Flatpak and a Scoop install are treated as packaged: "Check for updates" and `axross-printer update` do not
  try to replace the program there and say how to update it.
- The window takes files on the command line (and from "Open with": PDF, JPEG, PNG, text). They open the print
  dialog; nothing is printed before you click.
- PACKAGING.md for distributions; screenshots in the AppStream metadata.

### Fixed
- What follows `--` is no longer read as `--lang` or another option of the start.
- A file whose name is not UTF-8 text is left out and named in the window, not looked for under another name.
- More than 5000 files or folders in one drop: the window says how many were left out.

## 0.1.0 - 2026-12-30

The first release. axross-printer prints **directly to the printer**, without CUPS, the Windows spooler or
another print system: a window and a command line that share one engine, for Linux, macOS and Windows.

**No real printer has been used to test it yet** (see *Known limits*).

### Printing
- IPP and IPPS (AirPrint, IPP Everywhere), raw port 9100 with PJL, LPD and USB.
- PDF, pictures and text. A PDF goes out untouched when the printer takes PDF; otherwise it is rendered here
  (PWG Raster, Apple URF; experimental: PCLm, PCL XL, PCL 5, PostScript). No Ghostscript needed.
- Copies, two-sided, paper size, colour, page ranges, scaling; a preview before you print.
- Ready-made PostScript, PCL and other printer files, or any file sent as it is (`--as-is`).
- Several files at once: a queue with one job per file, where one failure does not stop the others.

### Finding and managing printers
- Discovery on the local network (mDNS, an opt-in subnet probe) and of USB printers.
- Status, supplies, page count, the printer's job queue, cancel and identify, as far as the printer and the
  connection offer them.
- Suggests a better protocol (such as IPPS) when the same printer offers one; it does not switch unless you
  say so.

### Security
- Encrypted by default; a printer's certificate is pinned after you compared its fingerprint, and a changed
  certificate is refused. Unencrypted IPP only per printer, with a warning.
- Files that carry printer-control commands, or code that cannot be checked, get a warning before they are
  sent; a strict mode refuses them.
- No telemetry.

### Window and command line
- A file browser made for printing, with search, preview and drag and drop; dark and light theme.
- Quit asks first while jobs are running or waiting.
- German, English, Polish and Spanish, in the window and on the command line.

### Downloads and updates
- Linux x86_64 (glibc 2.34 or newer; also an AppImage of the window), macOS (universal, with a DMG) and
  Windows x64. The list of checksums (`SHA256SUMS`) is signed by the maintainer.
- Updates are **off** until you turn them on or ask; only a correctly signed release is installed.

### Known limits
- **No real printer was used**: not over the network, raw 9100, LPD or USB. Everything was tested against
  fake printers, against files written by CUPS and, on Linux, against CUPS's software printer. Expect
  problems on real devices and please report them.
- Windows and macOS: the automated tests pass there, but the programs have not been used by hand. USB on both
  is untried, and so is discovery on a real network.
- PCLm, PCL XL, PCL 5 and PostScript output is experimental; PCL 5 prints black and white only.
- The warning for printer files is a heuristic, not a sandbox, and was not measured on real driver output.
- Not included: scanning, fax, printer configuration, WSD, IPP-USB, SMB; a job list for raw, LPD and USB;
  host-based (GDI, SPL, ZjStream) printers.
- Deleting in the file browser is permanent: there is no trash.
- The programs are not signed by Apple or Microsoft: macOS and Windows may ask you to allow them.
