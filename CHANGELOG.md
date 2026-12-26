# Changelog

axross-printer prints directly to network and USB printers.

## Unreleased (0.1.0)

### Added
- **IPP/IPPS client** (own codec, HTTP/1.1 and TLS layers): Get-Printer-Attributes, Print-Job, Validate-Job, Get-Jobs, Get-Job-Attributes, Cancel-Job, Identify-Printer; trust on first use with certificate pinning; plain `ipp://` only per printer.
- **Raw 9100 with PJL** (typed job wrapper, read-only status queries), **LPD**, **USB** (Linux lp and nusb, Windows usbprint, macOS nusb).
- **Discovery**: mDNS, SNMP Printer-MIB status, opt-in subnet probe, USB listing.
- **Render pipeline**: PDF passthrough; PDF (hayro), images and text to PWG Raster, Apple URF, PCLm, PCL XL, PCL 5, PostScript; images and text into PDF.
- **CLI**: `discover add remove printers info status print jobs cancel identify trust history gui`.
- **GUI**: printer list with status and supplies, print dialog with page preview, add flow, job queue, history, certificate and plain-IPP dialogs; dark by default.
- Passthrough scanner for printer-control content; job history without content.
- Tests against fake printers, CUPS reference files, parser mutation tests, kittest GUI tests, time-budget tests against stalling printers.
