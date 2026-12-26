# Changelog

axross-printer prints directly to network and USB printers.

## Unreleased (0.1.0)

### Review 1 fixes
- **Passthrough scanner redesigned** (docs/SCANNER.md): whole file, UEL segments each in their language, PJL allow-list, PostScript tokenised with everything that can hide code suspicious, PCL 5 grammar walk, PDFs scanned for UEL/PJL; measured on a 58-file corpus (0 false positives) and a refused-by-design set; stated plainly as a heuristic, not a sandbox.
- mDNS: records merge only when host AND UUID agree; `rp` and paths validated (strict charset, no CR/LF, `%XX` rules); public IPv4 addresses refused, global IPv6 marked; LPD queue names validated also for status.
- TLS: a handshake failure after the leaf matched the pin is reported as such, never as an unknown certificate.
- IPP: the IPP 1.1 retry resends the document; IPv6 `Host` headers have brackets; job names are cut at 255 bytes on a character boundary; duplicate attributes no longer misattribute values; no password with `--insecure-tls`.
- Budgets: one parse and one deadline per rendered job, a page cap and an output cap, shared input (no triple copy), a cap on abandoned render workers; PJL status queries only when the profile says `pjl`; LPD retries only before the data file (no double print); two identical USB printers are an ambiguity (use `?path=<port>`); a trust question during an open one is queued, never dropped.
- PCL 5 logical page offset; PostScript output flushes its filters after `image`; PCLm header (`%PDF-1.7` then `%PCLm 1.0`) with correct xref offsets; PCL XL pad bytes explicit.
- Font licence notices (OFL 1.1, Ubuntu Font Licence, MIT) in LICENSE-FONTS.txt, NOTICE and the About window.
- Pin files private (0600), fsynced, case-insensitive host key; a pin that cannot be saved no longer fails a job that was sent; the detached log never falls back to /tmp.
- Cross-check of PostScript, PCLm, PCL 5 and PCL XL against an independent decoder (scripts/xcheck/xcheck.py).

### Added
- **IPP/IPPS client** (own codec, HTTP/1.1 and TLS layers): Get-Printer-Attributes, Print-Job, Validate-Job, Get-Jobs, Get-Job-Attributes, Cancel-Job, Identify-Printer; trust on first use with certificate pinning; plain `ipp://` only per printer.
- **Raw 9100 with PJL** (typed job wrapper, read-only status queries), **LPD**, **USB** (Linux lp and nusb, Windows usbprint, macOS nusb).
- **Discovery**: mDNS, SNMP Printer-MIB status, opt-in subnet probe, USB listing.
- **Render pipeline**: PDF passthrough; PDF (hayro), images and text to PWG Raster, Apple URF, PCLm, PCL XL, PCL 5, PostScript; images and text into PDF.
- **CLI**: `discover add remove printers info status print jobs cancel identify trust history gui`.
- **GUI**: printer list with status and supplies, print dialog with page preview, add flow, job queue, history, certificate and plain-IPP dialogs; dark by default.
- Passthrough scanner for printer-control content; job history without content.
- Tests against fake printers, CUPS reference files, parser mutation tests, kittest GUI tests, time-budget tests against stalling printers.
