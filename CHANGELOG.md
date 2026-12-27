# Changelog

axross-printer prints directly to network and USB printers.

## Unreleased (0.1.0)

### File browser, drag and drop, batches
- **GUI Files tab**: path bar, Back/Forward/Up/Home, places, volumes, bookmarks, recent folders, a sortable list (name, size, type, modified), printable-only filter with "All files", hidden files, instant filter (substring or glob) and a recursive search on a worker (cancellable, live results, depth/count limits, skips unreadable folders, never follows links), New folder, Rename (F2), Copy/Cut/Paste, move by dragging, Delete (permanent, confirmed; no trash: documented gap), "Show in file manager", conflicts (replace / skip / keep both, "for all"), progress with Cancel, per-file errors, a bounded preview (text lines, first page of a PDF or picture), keyboard (Enter, Backspace, Ctrl+A/C/X/V, Delete, F2, type-ahead), Ctrl/Shift selection. Settings in `ui.toml` (store lock, atomic write). All file system calls are on workers; a stalled mount never hangs the window (time-budget tests with a stalling file system).
- **Drag and drop**: files dropped from the file manager onto a printer (or the window) and dragged from the browser onto a printer start a print for it; a dropped folder asks how many printable files it holds (subfolders on request).
- **Batches**: one job per file in a visible queue with per-file state and progress, cancel one or all, a failure never stops the others, sequential by default or all at once for IPP, scan warnings per file, "as is" / "rendered" per row. CLI: several files print in order with per-file results, `--continue-on-error` (default) and `--stop-on-error`, exit 0 / 1 / 2.

### Send as it is
- **`print --as-is`** (alias `--raw-file`): the file's bytes go out unchanged, nothing rendered, converted or wrapped, whatever the format. IPP announces the sniffed format (or `application/octet-stream`); a format the printer does not list is a warning and is sent anyway. Raw 9100 and USB: the bytes only, even when the profile says PJL; `--pjl-wrap` adds only the UEL / `@PJL JOB` / `EOJ` envelope with copies, duplex and paper. LPD: the binary data file as before. Options that need rendering (scaling, dpi, format, orientation, ranges on raw printers) are ignored with a warning; IPP job attributes still go.
- **Setting and per printer**: "Always send files as they are when possible" (`as_is` in `settings.toml`, off by default, only for formats the printer takes) and a printer's own choice (`as_is` in `printers.toml`; `add --as-is|--render`; a box on the printer's page in the GUI). `--render` turns it off for one run. GUI print dialog: "Send file as it is (no conversion)" with the plan line ("send the file as it is: application/pdf over IPP").

### Scanner policy: warn, never block (by default)
- **The scanner no longer blocks anything by default.** Both classes (printer control, code that cannot be checked) are a warning with the reasons and the file is sent. CLI: `warning:` lines on stderr, the count in the output (`scan_warnings` in `--json`), exit 0 if the job went through. GUI: a banner with a "details" link in the print dialog (and in the row of each file of a batch), never a dialog that stops a job.
- **Settings** (`settings.toml`, also in the GUI's new Settings window): `scan_warnings` (default on; off: nothing is scanned, nothing is shown) and `strict_scan` (opt-in, default off): the old behaviour, control refused and dynamic code only after the per-job agreement. CLI flags override the file for one run: `--no-scan-warnings`, `--strict-scan`; `--allow-printer-control` and `--allow-dynamic-ps` are accepted everywhere and mean something only in strict mode. The per-job dialog exists only in strict mode.
- Threat model unchanged (docs/SCANNER.md, "The policy").

### Review 2 fixes
- **Scanner policy rethought** (docs/SCANNER.md): findings are *control* (named device operations: refused, only `--allow-printer-control`) or *dynamic code* (computed operators, `dictstack` / `systemdict` walks, patched procedures, `stopped` on computed objects, binary tokens 0x80-0x9f, unknown page languages, PDF `/Subtype /PS`): a warning that the printer would run arbitrary PostScript, with a per-job override (`--allow-dynamic-ps`, a confirmation dialog in the GUI). The first `ENTER LANGUAGE` wins; KPDL3, BR-Script and other PostScript clones are scanned as PostScript, unknown languages strictly. Well-known driver idioms in DSC documents pass (`{version cvx exec} stopped`, `get exec` of a literal key, `quit` in an error procedure, Type 1 fonts, which are decrypted and checked): 35 of 35 real PostScript files on the build machine pass (4 were refused before), the review's bypass probes are flagged. The corpus is made of reconstructed driver prologs, not driver output: more false positives are expected.
- The refusal text is written for the UI it is shown in (CLI flags, GUI dialog).
- PostScript output: the image and the flush of its ASCII85 filter are one procedure run with `exec`, so no left-over of the filter is read as program text. The cross-check now runs the PostScript in a small interpreter and decodes the page device, scale, Decode and samples; it fails without Python (CI always; locally unless `AXP_XCHECK_SKIP=1`).
- IPP: the answer must carry the request id; ignored or substituted attributes (status 0x0001/0x0002) are shown as a warning of the job; `Expect: 100-continue` for documents of 1 MiB or more; the dead redirect code is gone; the IPv6 zone id is escaped in `Host`.
- Settings: the printer list and the pins are written under a lock (GUI and CLI at once); a pin is removed regardless of case. A saved USB path that is gone no longer selects another printer of the same name unless a serial number says it is the same one; the USB listing opens at most eight printers and stops after six seconds. Input files are read with a limit. A trust answer settles the queued questions about the same certificate.
- Clippy is clean on the Windows and macOS targets.

### Review 1 fixes
- **Passthrough scanner redesigned** (docs/SCANNER.md): whole file, UEL segments each in their language, PJL allow-list, PostScript tokenised with everything that can hide code suspicious, PCL 5 grammar walk, PDFs scanned for UEL/PJL; measured on a 58-file corpus (0 false positives on those files, which hold no driver output); stated plainly as a heuristic, not a sandbox.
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
