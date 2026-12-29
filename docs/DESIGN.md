# axross-printer: design

Status: 2026-12-26. Design (phase 1) and the 0.1.0 implementation (phase 2: see section 12). Local repo, no GitHub, no push.

axross-printer prints **directly to the printer**, without CUPS and without the Windows spooler. Linux, macOS, Windows. Network and USB. CLI and egui GUI, with the printer functions (status, supplies, jobs, cancel, identify) built in.

Network access during research: crates.io (API) and github.com (raw + clone) only. RFC editor, IETF, pwg.org, usb.org, pdfium.googlesource.com were not reachable. Protocol facts below that cite those hosts come from the specs as known; they are marked **[verify]** where a spec re-read is needed before coding. Add `www.rfc-editor.org`, `ftp.pwg.org` and `www.pwg.org` to the allow-list if you want me to verify them against the texts.

## 0. Rules (checked in every review)

- **No GUI freeze.** The GUI never touches a socket, a USB handle or a PDF. Every network and USB call has a hard timeout; every render has a time and memory budget; all of it runs on worker threads with cancel tokens. End-to-end regression tests with a hostile fake printer (accepts, then stalls) assert a time bound.
- **Supply chain.** Every dependency goes through the cargo gate (`security/cargo_baseline`); prefer crates already reviewed in other axross projects; full lock audit before every release.
- **Printing only.** No PJL file-system or NVRAM commands, no configuration writes to printers, in the default build (see 7.3).
- **No secrets in logs or argv.** Credentials come from the keyring or stdin/env file, never from the command line.
- **No telemetry, no phone-home.** The only traffic is to printers the user names or discovers on the local link.
- Shared modules: `diag` (log, crash.log, SIGUSR1 dump, GUI-stall watchdog) and `desktop-entry` copied from `axross-shared` with `kit.lock`; CLI detach as in amp's `src/detach.rs` (GUI starts from a terminal detach unless `--foreground`/`-F`/`--debug`; one-shot subcommands never detach); dock icons (logo family, app_id/WM_CLASS `axross-printer`, .desktop + hicolor icons, .icns, .ico); README shape (short README + `docs/README-full.md`); a complete independent review before any release; every release has a `vX.Y.Z` tag and binaries.

## 1. Architecture

Cargo workspace (edition 2024, Apache-2.0 like wifi-manager). No async runtime: std threads plus channels. Reason: the protocols are request/response, the GUI needs cancel and time budgets, and tokio+reqwest would add ~100 crates.

| Crate | What | I/O |
|---|---|---|
| `axross-printer-core` | Types: `Printer`, `Capabilities`, `JobOptions`, `JobState`, `Supply`, errors; config (TOML), known-printers store (TLS pins), quirks table | files only |
| `axross-printer-ipp` | IPP codec (RFC 8010), HTTP/1.1 client, TLS (rustls), operations (Get-Printer-Attributes, Print-Job, Validate-Job, Create-Job/Send-Document, Get-Jobs, Get-Job-Attributes, Cancel-Job, Identify-Printer) | TCP/TLS |
| `axross-printer-raw` | Port 9100 sender, PJL (status/ID queries only, job wrapper), LPD client (RFC 1179) | TCP |
| `axross-printer-discover` | mDNS/DNS-SD browse, SNMP (own minimal BER, Printer-MIB), optional subnet probe, WSD later | UDP |
| `axross-printer-usb` | USB printer enumeration, IEEE 1284 Device ID, bulk transport; backends per OS (7.4); IPP-USB transport | USB |
| `axross-printer-raster` | Pure encoders, no I/O: PWG Raster, Apple URF, PCLm, PCL 5 raster, PCL XL, PostScript image output; colour/gray/bilevel conversion, halftone | none |
| `axross-printer-render` | Input to pages: PDF (hayro), images (image crate), SVG (resvg, P2), text (own layout + ab_glyph); sniffer for passthrough formats | files |
| `axross-printer-engine` | Capability negotiation, pipeline planner, job runner with cancel and budgets, job history | uses the above |
| `axross-printer-testkit` | Fake IPP printer, fake LPD and 9100 listeners, fake SNMP agent, fake USB device, fixtures loader | loopback |
| `axross-printer-cli` / `-gui` | The apps | |

The engine is the only place that knows about both "what the printer can take" and "what the input is". CLI and GUI call the same engine API (every GUI action has a CLI equivalent).

Printer addressing: URIs `ipp://host[:631]/path`, `ipps://...`, `socket://host:9100` (CUPS convention), `lpd://host/queue`, `usb://Make/Model?serial=...`. Saved printers live in `~/.config/axross-printer/printers.toml` (not a CUPS queue; no root).

## 2. Protocols

### 2.1 IPP (the primary path)

Sources: RFC 8010 (encoding, HTTP transport) https://www.rfc-editor.org/rfc/rfc8010, RFC 8011 (model, operations) https://www.rfc-editor.org/rfc/rfc8011, PWG 5100.13 (job/printer extensions: Identify-Printer, Get-Jobs ext), PWG 5100.14 IPP Everywhere https://ftp.pwg.org/pub/pwg/candidates/cs-ippeve10-20130128-5100.14.pdf, PWG 5100.18 IPP Shared Infrastructure Extensions (auth, `ipp-features-supported`). **[verify]**

- Transport: HTTP/1.1 POST `Content-Type: application/ipp`; `ipp://` = HTTP on 631 (we speak plain HTTP, with optional `Upgrade: TLS/1.0` skipped), `ipps://` = TLS from the first byte (rustls, 631 or 443). Chunked request bodies and `Expect: 100-continue` for large documents; printers often close after each response (no keep-alive assumption).
- Version: send 2.0 (fall back to 1.1 on `server-error-version-not-supported`); read what the printer answers in `ipp-versions-supported`.
- Operations: Get-Printer-Attributes 0x000B, Print-Job 0x0002, Validate-Job 0x0004, Create-Job 0x0005 + Send-Document 0x0006 (for streaming and per-document options), Get-Jobs 0x000A, Get-Job-Attributes 0x0009, Cancel-Job 0x0008, Cancel-My-Jobs 0x0039, Identify-Printer 0x003C. Required operation attributes: `attributes-charset` (utf-8), `attributes-natural-language`, `printer-uri`, `requesting-user-name`, `job-name`, `document-format`.
- Capability read (one Get-Printer-Attributes, `requested-attributes` = the set we use, then the full set once for the fixture/diagnostics): `document-format-supported/-default/-preferred`, `ipp-features-supported` (contains `ipp-everywhere`), `ipp-versions-supported`, `operations-supported`, `pwg-raster-document-resolution-supported`, `pwg-raster-document-type-supported`, `pwg-raster-document-sheet-back`, `urf-supported`, `pclm-source-resolution-supported`, `pclm-compression-method-preferred`, `pclm-strip-height-preferred`, `print-color-mode-supported`, `sides-supported`, `media-supported`, `media-col-database`, `media-ready`, `media-source-supported`, `print-quality-supported`, `printer-resolution-supported`, `print-scaling-supported`, `copies-supported`, `page-ranges-supported`, `output-bin-supported`, `printer-state`, `printer-state-reasons`, `printer-is-accepting-jobs`, `marker-names/-levels/-colors/-types/-low-levels/-high-levels`, `printer-device-id`, `printer-uuid`, `printer-make-and-model`, `printer-info`, `printer-location`, `uri-authentication-supported`, `uri-security-supported`, `printer-icons`.
- Defensive reading: unknown value tags are skipped by length, collections (begCollection) nest-limited, per-attribute and total size caps (default 1 MiB response), counts capped. Real printers send bad data (wrong lengths, duplicated attributes, `unknown` out-of-band values, non-UTF-8 text): lenient where it is safe, hard error where it is not.
- Auth: `uri-authentication-supported` says `none`, `requesting-user-name`, `basic`, `digest`, `negotiate`. Basic only over TLS (refused on plain `ipp://` unless `--allow-insecure-auth`, which is not offered in the GUI). Digest (RFC 7616, SHA-256 preferred) allowed over plain HTTP with a warning (the password is not sent, but the job is readable). Kerberos/Negotiate and OAuth: not planned.
- Job tracking: Print-Job returns `job-id`/`job-uri`; poll `Get-Job-Attributes` (`job-state`, `job-state-reasons`, `job-impressions-completed`) with backoff and a visible cancel. `Validate-Job` is run before the real job for IPP printers that support it, so an unsupported option fails before the data is sent.

### 2.2 Raw port 9100 (AppSocket/JetDirect) and PJL

- 9100 is a plain TCP byte stream to the printer's interpreter; no negotiation, no job feedback beyond TCP. Close only after the last byte is acknowledged by TCP (send FIN, wait for the peer's close with a timeout) so tail data is not lost.
- PJL wrapper (HP, widely cloned): `ESC%-12345X` (UEL), `@PJL JOB NAME="..."`, `@PJL SET COPIES=n`, `@PJL SET DUPLEX=ON`, `@PJL SET PAPER=A4`, `@PJL ENTER LANGUAGE=PCLXL|PCL|POSTSCRIPT|PDF`, document data, UEL, `@PJL EOJ`, UEL. Job-scope `SET` only; `DEFAULT` is never sent (it changes the printer permanently).
- Status (read-only, bidirectional printers): `@PJL INFO ID`, `INFO STATUS`, `INFO CONFIG` (lists `LANGUAGES`), `INFO PAGECOUNT`, `INFO MEMORY`, `INFO SUPPLIES` where present, `@PJL USTATUS DEVICE|JOB|PAGE|TIMED` for job feedback (the printer sends `@PJL USTATUS JOB END` etc. on the back channel). Many printers ignore PJL; the code treats a missing answer as "unknown", never as an error.
- Injection: the job name and every value placed into a PJL line are validated (no CR, LF, ESC, `"`, `@`, NUL; length cap); the UEL is checked in user passthrough data (7.3).
- Language choice for 9100 without IPP: see 4.3.

### 2.3 LPD (RFC 1179)

Source: RFC 1179 https://www.rfc-editor.org/rfc/rfc1179 **[verify]**

- TCP 515. Receive-a-printer-job: `\002 <queue>\n`, ack byte 0; then sub-command `\002 <count> cfA<NNN><host>\n` + control file + `\0`, ack; `\003 <count> dfA<NNN><host>\n` + data + `\0`, ack. Job number 3 digits, host name in the file names. Control file lines: `H host`, `P user`, `J jobname`, `N file`, `l dfA...` (print raw, no filtering), `U dfA...`, `U` unlink. Use `l` (binary passthrough), never `f`.
- Source port: RFC 1179 says 721-731. Some old printers enforce it. Binding below 1024 needs root or CAP_NET_BIND_SERVICE (Linux), root (macOS), and works normally on Windows. Plan: connect from an ephemeral port first; if the printer resets the connection, retry from 721-731 only when the process may bind them (try, do not require root); the error text says which. Never ask for root.
- Queue names are vendor-specific (`raw`, `lp`, `PASSTHRU`, `binary_p1`, `PORT1`...). `printers.toml` stores the queue; `discover` offers the `rp` TXT field from `_printer._tcp`.
- Also: queue status (`\003`/`\004`) read-only, remove job (`\005`) only for our own jobs.
- Data-file size: send the real size (we always spool the finished job to memory/temp file first), never size 0 / streaming.

### 2.4 SMB printing

Out of scope for P0-P2 (needs SMB1/2 print-spooler RPC, a large attack surface; the OS already does it). Revisit only on user demand.

### 2.5 USB

Facts (USB Printer Class 1.1, class 0x07 subclass 0x01; protocol 1 unidirectional, 2 bidirectional, 3 IEEE 1284.4, 4 IPP-USB) **[verify against usb.org doc]**:

- Bulk OUT (and bulk IN for protocol 2) endpoints. Class requests: GET_DEVICE_ID (bRequest 0; first 2 bytes big-endian length, then `MFG:..;MDL:..;CMD:PCL,PCLXL,POSTSCRIPT;CLS:PRINTER;SN:..;`), GET_PORT_STATUS (bRequest 1; paper-empty, select, not-error bits), SOFT_RESET (bRequest 2). The IEEE 1284 `CMD:` (a.k.a. `COMMAND SET:`) field is our language probe for USB.
- IPP-USB (protocol 4): HTTP/1.1 carrying IPP over bulk pipes, with 2 or more such interfaces so several HTTP connections can run. Reference implementation: OpenPrinting ipp-usb (Go, BSD-2-Clause) https://github.com/OpenPrinting/ipp-usb; spec "IPP USB" https://www.usb.org/document-library/ipp-protocol-10. Quirks handled by ipp-usb (buggy devices, connection limits, "HTTP over USB" framing errors) are in its README and `ipp-usb-quirks`; copy the ideas, not the code. A device in this mode usually has the classic 7/1/1-2 interface too; its IPP side is far better.

Backends and honest practicality:

| OS | Classic printer class (7/1/1,2) | IPP-USB (7/1/4) | Notes |
|---|---|---|---|
| Linux | `/dev/usb/lp*` when the `usblp` driver is bound (no extra deps, needs `lp` group or a uaccess udev rule we ship); else `nusb` with kernel-driver detach (needs a udev rule granting access to the device node) | `nusb` (pure Rust, usbfs). If the `ipp-usb` daemon already owns the device, we find it by mDNS/`localhost:60000` and treat it as network IPP | Practical, best-tested path. Unit-testable with a fake. Real device needed for P1 sign-off |
| macOS | `nusb` (IOKit). Works unsandboxed without root when no other process holds the interface (CUPS' backend only holds it during a job). The OS may bind its own class driver; behaviour must be tested on hardware | `nusb` | **[unverified: no Mac in the sandbox; CI has macOS runners but no printers]** |
| Windows | `usbprint.sys` owns every printer interface. Practical user-mode route without the spooler: open the `GUID_DEVINTERFACE_USBPRINT` device path (SetupDi enumeration, `windows-sys`) with `CreateFile`, then `WriteFile`/`ReadFile`; `IOCTL_USBPRINT_GET_1284_ID` gives the Device ID. **[verify the ioctl code and read behaviour on hardware]** | Windows 10+ has its own IPP class driver for 7/1/4 devices and exposes a network-style queue; direct IPP-USB needs WinUSB, which is not bound to printers by default | `nusb` (WinUSB) only works for devices the user rebinds with a tool such as Zadig: **not practical, not offered**. Raw `usbprint` path is the plan; IPP-USB on Windows is a "use the device's network address or its WSD/IPP endpoint" fallback |

Decision: `rusb`/libusb is **not** used (MIT, but a C library + build.rs + libusb1-sys; the sandbox has no gcc; and `rusb` has had no release since 2024-04). `nusb` 0.2.10 (Apache-2.0 OR MIT, 8 packages, pure Rust, Linux/macOS/Windows) is the library choice. libusb stays a documented fallback only if nusb fails on a real macOS printer.

### 2.6 Discovery

- **mDNS/DNS-SD** (RFC 6762/6763), via `mdns-sd`: `_ipp._tcp`, `_ipps._tcp`, `_ipp-tls._tcp` (legacy), `_printer._tcp` (LPD), `_pdl-datastream._tcp` (9100), `_universal._sub._ipp._tcp` (AirPrint sub-type). TXT keys we use: `rp`, `ty`, `note`, `pdl`, `URF`, `UUID`, `adminurl`, `product`, `usb_MFG`, `usb_MDL`, `Color`, `Duplex`, `Copies`, `TLS`, `kind`, `printer-type`, `txtvers`, `qtotal`. A discovered printer is merged by `UUID` (else host+path) across services; preference ipps > ipp > socket > lpd. No query is sent to a non-link-local address.
- **SNMP** Printer-MIB (RFC 3805) and Host Resources (RFC 2790), read-only GET/GETNEXT, v1/v2c with community `public` as the only default (a community string is a cleartext credential: custom ones are stored in the keyring and a warning is shown; v3 later, P2). Own minimal BER encoder/decoder (about 300 lines, fuzzed) instead of `snmp2` (pulls `asn1-rs`, `nom 7`, `thiserror 1`, `rusticata-macros`, `minimal-lexical`: 15+ new packages). OIDs: `sysDescr` 1.3.6.1.2.1.1.1.0; `prtGeneralPrinterName` 1.3.6.1.2.1.43.5.1.1.16; `hrDeviceStatus` 1.3.6.1.2.1.25.3.2.1.5; `hrPrinterStatus` 1.3.6.1.2.1.25.3.5.1.1; `hrPrinterDetectedErrorState` 1.3.6.1.2.1.25.3.5.1.2; `prtMarkerSuppliesTable` 1.3.6.1.2.1.43.11.1.1 (description .6, max capacity .8, level .9; -2 = unknown, -3 = "some remaining"); `prtInputTable` 43.8; `prtInterpreterTable` 43.15 (`prtInterpLangFamily`: the supported languages for raw printers); `prtMarkerLifeCount` 43.10.2.1.4 (page count); `prtAlertTable` 43.18. This is the only way to learn languages and supplies of a raw-9100-only printer without PJL. **[verify OIDs against RFC 3805]**
- **Subnet probe**: opt-in only ("Scan this subnet"), connect to 631/9100/515 with a small connect timeout and a global rate limit and cap (/24 default). Never automatic.
- **USB**: list devices with class 7 from nusb/usbprint; read the Device ID.
- **WSD** (WS-Discovery, UDP 3702 multicast, SOAP): P2, Windows-network printers only; XML parsing surface, so it waits for the fuzzing infrastructure.

### 2.7 A better protocol of the same printer

Rule: after a successful connection the tool checks whether the same device offers a better protocol, and suggests it; the user (or the opt-in setting) decides. Code: `axross-printer-engine/src/upgrade.rs`; cache `alternatives.toml` (core `store.rs`); CLI `upgrade`; GUI notice (`views.rs`, `worker.rs`).

- **Probe** (`probe`, one worker, one 5 s budget, the endpoints asked at the same time, each with its own short limits; the caller's cancel and the budget end every worker): IPPS 631 then 443 (own path first, then `/ipp/print`), plain IPP 631, raw 9100, LPD 515 (queue `lp` when unknown). IPP/IPPS: Get-Printer-Attributes as user `anonymous`, no credentials (`ctx.auth` is dropped), TLS only against the pin: an unpinned certificate is `needs_trust` and the probe **never pins** (only `switch` does, after the identity check). Raw: a bare connect; PJL `INFO ID` only when `saved.pjl`. LPD: a bare connect, no job. The probe's own endpoint is skipped.
- **Identity** (`Identity {uuid, serial, mac}`, normalised; placeholders such as `0000` are no identifier): baseline = IPP attributes (`printer-uuid`, Device ID `SN:`), or SNMP `prtGeneralSerialNumber` and `ifPhysAddress` plus PJL for raw/LPD, the USB serial, and the DNS-SD UUID of a record that names the current endpoint. `compare`: every kind both sides have must agree (one that differs is a veto), no common kind is `Unknown` (never a guess). Raw and LPD endpoints are proven only by their own PJL serial or by a DNS-SD record that names that very endpoint with the baseline's UUID; SNMP is never attributed to them (it would be the address again). An unpinned IPPS endpoint borrows the identity read over plain IPP on the same port; that borrowed "same" only shapes the suggestion: `switch` reads the identity over TLS and needs it to agree by itself (a `needs_trust` endpoint is never switched on the borrowed proof).
- **Verdicts** are cached per endpoint (`same` + what proved it, `different`, `unproven`). `advice()` turns the cache and the printer's profile into the suggestion, at read time, so an opt-in or a "Never" applies at once: rank over the current endpoint's; IPPS always eligible; IPP only when the current is raw/LPD **and** `allow_plain_ipp`, else the note "available, unencrypted"; 9100 over LPD; USB gets notes only. "Not now" is a snooze of one endpoint for a week; "Never" and `no_probe` stop the probe itself.
- **Re-check** (`is_due`): the address changed, the last connection failed (`note_failure`, set by the CLI/GUI on unreachable/timeout), or a day passed.
- **Switch** (`switch`): the cached endpoint must not be `different`; IPP/IPPS is asked again with the pin (or the fingerprint the user confirmed through the trust flow) and must still compare `Same`, or `Unknown` with a cached `same` proof; only then the certificate is pinned and the profile changed: IPPS drops `language`/`pjl` (the printer says them), the user's choices (colour, duplex, paper, as-is) stay, the old profile becomes `fallback` (one level, swapped by `revert`). A different identity is refused with nothing changed. **Never another host**: a target on a host other than the profile's is refused; only a USB printer may go to a network host, with `--confirm-other-host`, two independent identifiers (or the UUID over a certificate pinned before), and no credentials sent (a serial number is public: it is on the label and in the printer's own Device ID). The USB probe skips printers (and hosts) marked do-not-probe or never.
- **Tests**: fake printers on loopback with different protocol sets and identities (`tests/upgrade.rs`, CLI `tests/cli.rs`, GUI `upgrade_tests.rs`); the ports are moved onto them by `ProbePorts` (`AXROSS_PRINTER_PROBE_PORTS` is read by `UpgradeOpts::default()` for the binary tests).

## 3. Existing crates, judged

Supply-chain judgement: lean, maintained, licence-clean, no build scripts that fetch, no unnecessary async runtime. Versions from crates.io on 2026-12-26. "In baseline" = already reviewed in another axross project's `security/cargo_baseline`.

| Crate | Version / date | Licence | Packages added (normal deps) | Verdict |
|---|---|---|---|---|
| `ipp` (ancwrd1) https://github.com/ancwrd1/ipp.rs | 8.0.0, 2026-10-25 | MIT/Apache-2.0 | default = reqwest+tokio (async-client-rustls): ~100. Codec only (`default-features=false`): bytes, http, enum-as-inner, enum-primitive-derive (proc macros), num-traits, thiserror | **Not used.** Sync `client` feature uses `ureq`; TLS verifier cannot be customised for TOFU pinning without forking; the parser must be ours to fuzz. IPP is ~600 lines. Use it as a reference implementation and a test oracle (dev-dependency, codec only) |
| `mdns-sd` https://github.com/keepsimple1/mdns-sd | 0.23.1, 2026-12-18 | Apache-2.0 OR MIT | 15 total: flume, fastrand, if-addrs, mio, socket-pktinfo, socket2, spin, libc, ... | **Use** (own thread, flume channel; no tokio). Young active release: 14-day gate decides the exact pin. Alternative: write our own browse-only client (~400 lines): fallback if review finds problems |
| `nusb` https://github.com/kevinmehall/nusb | 0.2.10, 2026-12-22 | Apache-2.0 OR MIT | 8 on Linux (rustix, linux-raw-sys, slab, ...); windows-sys, io-kit-sys, core-foundation elsewhere | **Use** for USB (see 2.5). Release is 4 days old: pin 0.2.9 or wait out the 14 days |
| `rusb` | 0.9.4, 2024-04-27 | MIT | + libusb1-sys (C, build.rs) | Not used (C dep, stale, no gcc here) |
| `snmp2` | 0.5.3, 2026-11-02 | MIT OR Apache-2.0 | 22 with defaults off | Not used: write our own BER |
| `snmp` | 0.2.2, 2017 | MIT/Apache | | Dead |
| `rustls` (+ `ring`, `rustls-webpki`, `rustls-pki-types`) | 0.23.49, 2026-12-18 | Apache-2.0 OR ISC OR MIT | in baseline (amp, buddy) | **Use**, `ring` provider, `custom ServerCertVerifier`; no `native-certs`, no webpki-roots (printers rarely have public CAs; system roots optional via a small feature later) |
| `ureq` | 3.6.0 | MIT/Apache-2.0 | in baseline | Not used: own HTTP client needed for printer quirks (no keep-alive, bad chunking, 100-continue, size caps, TOFU) |
| `hayro` (+ `-syntax`, `-interpret`, `-font`, `-cmap`, `-jpeg2000`, `-jbig2`, `-ccitt`, `-postscript`) https://github.com/LaurenzV/hayro | 0.10.0, 2026-12-07 | Apache-2.0 OR MIT | 89 total; **31 not yet in any axross baseline** (the hayro-* family, pic-scale, brotli+alloc-*, fearless_simd_macros, pdf-writer, ...); vello_cpu, kurbo, moxcms, zune-jpeg, png, flate2 already reviewed | **Use** as the PDF renderer (pure Rust, read-only, 1,600+ PDF visual regression tests, MSRV 1.92). Weakness it states itself: robustness (timeouts/OOM on hostile PDFs) → render in a worker with a time budget, a memory cap and, in the CLI, optionally a child process. **Decision (review 3)**: the memory cap is a set of guards that run before anything is decoded (`render/src/guard.rs`: image dictionaries, inline images, and Flate/LZW/run-length stream sizes counted without keeping them), because an allocation failure aborts a Rust process and cannot be caught; a child process with `RLIMIT_AS` would also contain what the guards miss, but needs per-OS code (Windows job objects) and a second copy of the binary, and the guards also protect the print path. Residual: an inline image inside an encrypted PDF is not seen. Stuck workers are replaced by a bounded pool (hayro cannot be interrupted; each straggler holds at most what the guards allowed). Pre-1.0 API churn: pin exactly |
| `pdfium-render` + pdfium binary https://github.com/ajrcarey/pdfium-render, binaries https://github.com/bblanchon/pdfium-binaries | 0.9.8, 2026-12-19 | MIT/Apache-2.0 (crate); PDFium BSD-3 + Apache-2.0 + third_party notices | crate small, but a ~15 MB binary per OS/arch, downloaded or bundled, pinned SHA-256 | **Optional fallback behind a feature flag**, off by default: for PDFs hayro renders wrongly. The binary is outside cargo (gate: pinned SHA-256 like OpenH264). Decision for the user (open question 4) |
| `lopdf` | 0.48.0 | MIT | aes, cbc, nom, brotli-decompressor, ... (~25) | Not used: parse + edit not needed; `hayro-syntax` parses, `pdf-writer` writes |
| `pdf-writer` (typst) | 0.16.0, 2026-12-14 | MIT OR Apache-2.0 | 5 | **Use** to wrap images/text into PDF and to write PCLm |
| `krilla`, `printpdf` | 0.8.2 / 0.14.0 | Apache/MIT | heavy (fonts, svg) | Not used |
| `pdf_oxide` | 0.3.82 | | | Not evaluated further (young, daily releases) |
| `image` | 0.25.10 | MIT OR Apache-2.0 | in baseline (jpeg: zune-jpeg, png) | **Use**, features jpeg+png only first; tiff/webp/gif/bmp each as its own reviewed step |
| `resvg` | 0.51.0, 2026-12-07 | Apache-2.0 OR MIT | not in baseline; tiny-skia is | P2 (SVG input) |
| `ab_glyph` 0.2.33, `ttf-parser` / `owned_ttf_parser` | | Apache-2.0 | in baseline | **Use** for text-to-bitmap and embedded font metrics in the text renderer |
| `cosmic-text` 0.19.0 | | MIT OR Apache-2.0 | large (fontdb, swash, rustybuzz...) | Not used for P0: plain text needs no shaping. Revisit for complex scripts |
| `flate2`, `miniz_oxide`, `zune-jpeg`, `jpeg-encoder` 0.7.1 | | | flate2/zune-jpeg in baseline; jpeg-encoder new (needed for PCLm JPEG strips) | Use; review jpeg-encoder |
| `egui` / `eframe` 0.37 | | MIT/Apache-2.0 | in baseline | GUI, as wifi-manager and files-matrix |
| `clap` | | | not in baseline in the other repos (they use own arg parsing) | Follow wifi-manager's CLI parsing choice; decide at code time, no new dep without review |
| `toml`, `serde`, `serde_json`, `libc`, `windows-sys` | | | in baseline | Use; `windows-sys` features minimal (SetupAPI, Storage_FileSystem, IO) |
| `sha2` | | | not in baseline | Needed for TOFU fingerprints; `ring::digest` is already there: use that |

Excluded by licence (never linked, never shipped, not used as a test oracle in the repo): **MuPDF (AGPL), Ghostscript (AGPL), Poppler (GPL), cups-filters pdftoraster (it uses Poppler), HPLIP (GPL), GhostPCL (AGPL)**. CUPS itself (Apache-2.0 with GPL2/LGPL2 exceptions) and ippsample (Apache-2.0) are used only as test tools in CI, not linked.

## 4. Document formats and the conversion problem

### 4.1 What printers accept (and who)

| Format (MIME) | Who | Notes |
|---|---|---|
| `application/pdf` | most 2015+ IPP Everywhere / Mopria laser and inkjet printers, many office MFPs | Best quality and smallest data; interpreter quality varies (old firmware chokes on transparency, JBIG2, large fonts) |
| `image/pwg-raster` | **mandatory for IPP Everywhere** (with `image/jpeg`) | Defined resolutions in `pwg-raster-document-resolution-supported`, colour types in `-type-supported` (`sgray_8`, `srgb_8`, `srgb_16`, `black_1`...) |
| `image/urf` (Apple Raster) | **mandatory for AirPrint**; Brother, Canon, Epson, HP, Samsung/Xerox | `URF` TXT/attribute lists `W8,SRGB24,CP1,RS300-600,DM1,...` (colour space, resolution, duplex mode) |
| `application/PCLm` | Mopria Wi-Fi Direct, many HP; also PCLm-S | JPEG strips in a minimal PDF |
| `application/vnd.hp-PCLXL` (PCL 6) | HP, Brother, Kyocera, Ricoh, Xerox, most laser/MFP | Raster-only use is easy: BeginSession, BeginPage, BeginImage, ReadImage (RLE or JPEG), EndPage, EndSession |
| `application/vnd.hp-PCL` (PCL 5) | older lasers, label/matrix printers | Raster graphics `ESC*r..A`, `ESC*b..W` (compression mode 2 = PackBits) |
| `application/postscript` | Lexmark, Xerox, Kyocera, HP "PS" models, Brother "BR-Script" | Level 2 `image`/`colorimage` with Flate/RunLength/DCT filters |
| `image/jpeg` | IPP Everywhere, photo printers | Single page only; no copies/duplex per page |
| `text/plain` | many | Last resort for plain text; fixed layout by the printer |
| Host-based GDI / SPL / CAPT / ZjStream / vendor raster | cheap GDI laser printers, Samsung SPL, Canon CAPT, Lexmark GDI | **Not supported**: need proprietary encoders (GPL drivers). Report as "no usable language" |

### 4.2 What the tool needs

- **PDF in, PDF out** (printer accepts PDF): pass through untouched, apply options as IPP job attributes (`copies`, `sides`, `media`, `print-color-mode`, `print-scaling`, `page-ranges`). No render, no loss.
- **Anything to raster**: render to an RGB/gray bitmap at the printer's resolution, then encode (PWG/URF/PCLm/PCL XL/PCL/PS).
  - PDF: **hayro** (`hayro::render`, pure Rust, vello_cpu backend). Page boxes (MediaBox/CropBox, rotation) honoured; fit-to-page and orientation by us.
  - Images: `image` decode (JPEG, PNG), colour-managed to sRGB (EXIF orientation, ICC via moxcms already in the tree), scale/fit/centre in our own code.
  - Text: own monospace/proportional layout using an embedded open-licence font (e.g. DejaVu/Liberation, licence checked) with `ab_glyph`, or emit a PDF with `pdf-writer` (standard-14 Courier needs no embedding) and then follow the PDF path. P0 chooses the second: one code path.
  - SVG: resvg to bitmap (P2).
- **Image to PDF wrapping** (printer accepts PDF, input is an image/text): `pdf-writer`, JPEG embedded as DCT without recompression, PNG as Flate.
- **Banding.** A full A4 page at 600 dpi RGB is ~104 MB. Render at the printer's native/advertised resolution but cap by default at 300 dpi colour / 600 dpi gray (printer-supported values nearest to it); hayro renders whole pages, so the budget is a hard memory cap (default 512 MB) and the job fails cleanly ("page too large for this resolution") instead of OOM. Tile-rendering via transform offsets is a P2 optimisation if hayro's API allows it.
- **Bilevel printers** (`black_1`, PCL bilevel): ordered/blue-noise dither in `axross-printer-raster` (own, small).

### 4.3 Pipeline per capability, with fallback order

Selection runs in the engine on `Capabilities` (from IPP attributes, mDNS TXT, SNMP, PJL/1284 Device ID, or the saved profile):

0. **Send as it is** (`--as-is`, the GUI box, or the setting "when possible", off by default; the printer may override it): a fifth mode, `AsIs`, decided before everything below. No planner decision, no conversion, no PJL wrapper from the profile: the file's bytes go out unchanged with the sniffed format (IPP `document-format`, `application/octet-stream` if unknown). A format missing from `document-format-supported` is a warning and the job is sent anyway (Validate-Job is skipped, it would only refuse first). Rendering-only options (scaling, dpi, format, orientation and ranges where the printer cannot apply them) are ignored with a warning; pure IPP attributes still go; on raw/LPD/USB copies, duplex and paper are carried only by the opt-in `--pjl-wrap` envelope (UEL, `JOB`, `EOJ`, no `ENTER LANGUAGE`). The scanner runs as the scan settings say. "When possible" means only for files in a format the printer takes (IPP: listed; raw: the profile's language).
1. **Input already in an accepted format and no transform needed** → passthrough (PDF, JPEG, PWG/URF/PCL/PS files after the security scan in 7.3).
2. **IPP with `application/pdf`** and not on the quirks "bad PDF" list → PDF (convert images/text to PDF by wrapping).
3. **`image/pwg-raster`** (IPP Everywhere baseline, well-defined) → rasterise, PWG Raster.
4. **`image/urf`** → rasterise, URF (same raster, different headers; some printers only do URF).
5. **`application/PCLm`** → rasterise, PCLm.
6. **`application/vnd.hp-PCLXL`** → rasterise, PCL XL.
7. **`application/postscript`** → rasterise, PS level 2 (or, for image input, a direct PS image wrapper).
8. **`application/vnd.hp-PCL`** → rasterise, PCL 5 raster.
9. **`image/jpeg`** → only for image input (one image per job).
10. **`text/plain`** → only for text input.
11. Else: error "printer accepts no format we can produce" listing what it does accept.

Why PDF before PWG: smaller, vector-quality text, the printer's own colour management. Why PWG before URF: IPP Everywhere's required, well-specified format; URF is a sibling used where PWG is absent. A quirks table (`quirks.toml`, by `printer-make-and-model`/1284 MDL) can force a format or forbid one (known-bad PDF interpreters); `--format` overrides.

Raw 9100/LPD/USB without IPP (no negotiation channel): language comes from, in order: the saved profile; USB 1284 `CMD:`; mDNS `pdl`; SNMP `prtInterpLangFamily`; PJL `@PJL INFO CONFIG` (`LANGUAGES`); then the user is asked (GUI) or `--language pclxl|pcl|ps|pdf|pwg|urf` is required (CLI). Never guess and send raster to an unknown interpreter: a wrong guess prints pages of garbage characters. Fixed preference when several are known: PCL XL, PS, PCL 5; `PDF` through `@PJL ENTER LANGUAGE=PDF` if listed.

### 4.4 Encoders (all ours, in `axross-printer-raster`, no I/O, `#![forbid(unsafe_code)]`)

- **PWG Raster** (PWG 5102.4 https://ftp.pwg.org/pub/pwg/candidates/cs-ippraster10-20120420-5102.4.pdf **[verify]**): sync word `RaS2`, big-endian, 1796-byte page header (PageSize, HWResolution, Width, Height, BitsPerColor/Pixel, BytesPerLine, ColorSpace, ColorOrder, Duplex/Tumble, NumCopies, ...), PackBits-style row compression with a line-repeat byte. Reference decoder lives in CUPS raster code (`cups/raster-stream.c`, Apache-2.0): use as spec reading and as test oracle through `rasterinfo`/`ipptool` built in CI, not copied.
- **Apple URF**: `UNIRAST\0`, page count, 32-byte page header (bits per pixel, colour space, duplex, quality, width, height, resolution), same PackBits family; documented in the cups-filters/`libcupsfilters` source (`urftopdf`, `rastertopwg`) https://github.com/OpenPrinting/libcupsfilters **[verify]** and in the AirPrint specification (not public). Test oracle: `ippeveprinter`/`ippsample` accepting our file, plus decoding with our own independent reader.
- **PCLm** (PCLm spec, PWG-adopted subset): a PDF subset (`pdf-writer`), each page = strips (JPEG/Flate/RunLength), top to bottom; strip height from `pclm-strip-height-preferred`. The first two lines are `%PDF-1.7` and `%PCLm 1.0` (review 1 round: the first version replaced the PDF line and shifted the xref offsets by a byte; the offsets are rewritten now and tested).
- **PCL XL** (PCL XL Protocol Class 3.0 Feature Reference; HP spec, not freely hosted **[verify availability]**): `) HP-PCL XL;3;0` header, tags (operators/attributes), image with RLE or JPEG. Written from the public descriptions of the binary protocol and the open-source decoders; verified with our own decoder and real printers, never against GPL/AGPL code.
- **PCL 5 raster**: `ESC E`, `ESC&l..A` (paper), `ESC*t..R` (resolution), `ESC*r..T/S/A`, `ESC*b2M` + `ESC*b..W` rows. PCL 5 Printer Language Technical Reference **[verify]**. The logical page is inset about 1/6 inch from the sheet: each page moves the cursor `ESC*p-N X` / `Y` (N = dpi/6 dots, relative) before the raster starts, so pixel (0,0) is the corner of the paper; the unprintable margin and the same inset at the right and bottom are cut by the printer. Compression mode 2 and `ESC*b#Y` need a LaserJet 4 or later.
- **PostScript level 2**: (after each `image` the ASCII85 filter on `currentfile` is flushed with `axa status { axa flushfile } if`, so no RunLength EOD or `~>` is left in the job stream: the same pattern as cairo's PostScript surface, read in `cairo-ps-surface.c`; the PLRM was not reachable, no interpreter was run) DSC header, `<< /PageSize ... >> setpagedevice`, `image`/`colorimage` with `/ASCII85Decode /FlateDecode` (or `/RunLengthDecode` for printers without Flate); JPEG via `/DCTDecode` (level 2).
- All encoders stream band by band to the `Write` sink (bounded memory) even though the first input is a whole page.

## 5. Security

### 5.1 TLS (IPPS) and trust

- rustls (ring), TLS 1.2 and 1.3 only. Printers speak TLS with self-signed certificates, often without SAN, with a CN of the model name, and sometimes expired. webpki name/validity checks therefore cannot decide trust for them; **fingerprint pinning does**.
- Trust modes per printer (`printers.toml`):
  1. `pinned` (default after first accept): SHA-256 of the DER leaf certificate (and its SPKI hash for display) stored in `known_printers.toml` (like `known_hosts`). The handshake signature is still verified with the certificate's key; only chain/name/validity are replaced by the pin.
  2. `system`: normal verification against OS roots (enterprise printers with a CA-signed cert; later feature).
  3. `insecure` : only by explicit `--insecure-tls` per command, never persisted, never in the GUI.
- TOFU UX: first connect to an unknown self-signed cert stops with the fingerprint, subject, issuer, validity and key type; CLI prompts on a TTY (`--trust-fingerprint SHA256:...` for scripts, `--yes` is not accepted for trust); GUI shows a dialog. **A changed certificate is a hard error** showing old and new fingerprint, never a one-click default; renewal after a printer firmware update is accepted only via an explicit "replace pin" action. The mDNS `UUID`/`adminurl` info is shown next to the fingerprint to help the user compare with the printer's panel.
- Limits of rustls to state plainly: no TLS 1.0/1.1, no SHA-1 signatures, RSA ≥ 2048 only (ring). Old printers with 1024-bit keys or TLS 1.0-only stacks fail on `ipps://`. They fall back to plain `ipp://` with a visible "unencrypted" mark, never silently. No OS-TLS fallback in P0.
- Redirects are **never followed** (the client answers "saved printer: use the final address"); a `426 Upgrade Required` says to use `ipps://`. (Review 1 L7: the first design said "followed to the same host, max 3"; not following is safer and is what the code does.)
- A handshake that fails AFTER the certificate matched the pin is reported as such ("the printer's certificate matches, but the TLS handshake failed: ..."): never as an unknown certificate, and never with an offer to trust the same pin again.
- A password is sent only over `ipps://` with a checked certificate (a pin or a fingerprint the user confirmed): never over `ipp://`, never with `--insecure-tls`.
- Credentials: Basic only over verified/pinned TLS; keyring (secret-service/Keychain/Credential Manager, the same approach as wifi-manager's decision) with a 0600 file fallback; never in argv (`--password-file`, `--password-stdin`, env `AXROSS_PRINTER_PASSWORD`), never logged (redactor on every log line, as wifi-manager's).

### 5.2 Hostile printers and hostile network

- All parsers (IPP, HTTP response head and chunked body, SNMP BER, mDNS TXT via mdns-sd, PJL replies, 1284 ID, LPD acks) have hard size, depth and count limits and no `unsafe`; no allocation from an attacker-controlled length before the limit check.
- Total per-request and per-job timeouts; connect, read and write timeouts separately; a stalled printer never blocks the caller.
- Hostile response data in the UI is displayed as plain text, control characters stripped (printer names, `printer-state-message`, job names), length-capped.
- SSRF-like behaviour: IPP `printer-uri`/redirect targets are never followed to another host automatically; discovered `adminurl`/`printer-more-info` links open in the browser only on user click.
- Fuzzing: `cargo-fuzz` targets for every parser (IPP, HTTP head/chunked, BER/SNMP, PJL status, 1284 ID, TXT records, raster decoders used in tests, PWG/URF readers), with a seed corpus from the recorded fixtures; plus a deterministic mutational test in `cargo test` (runs everywhere, including this sandbox without nightly) that flips/truncates fixtures and asserts "no panic, bounded time and memory".
- Input documents are untrusted too: PDF through hayro in a worker with time/memory budget; images with decoder limits (`image::Limits`); text with line/size caps.

### 5.3 Network exposure

- Discovery is link-local multicast and opt-in unicast probes. mDNS announces nothing (browse only).
- No server in the product: nothing accepts connections (the fake servers are test-only). While discovery browses, mdns-sd is bound to UDP 5353 for the answers.

### 5.4 PJL and printer-control commands

- Default and only mode: print and read-only status (`INFO ID|STATUS|CONFIG|PAGECOUNT|MEMORY|SUPPLIES`, `USTATUS`, `INQUIRE` of a fixed allow-list of variables). The PJL writer is a typed builder with an allow-list of statements; free-form PJL cannot be constructed from user input.
- Never sent: `FSDOWNLOAD`, `FSUPLOAD`, `FSDIRLIST`, `FSQUERY`, `FSDELETE`, `FSMKDIR`, `FSINIT`, `DEFAULT`, `SET` of anything not in the job allow-list (`COPIES`, `DUPLEX`, `BINDING`, `PAPER`, `ORIENTATION`, `RENDERMODE`, `QTY`, `RESOLUTION`, `OUTBIN`, `MEDIASOURCE`, `JOBNAME` via `JOB NAME`), `INITIALIZE`, `RESET`, `PASSWORD`, `DMCMD`, `OPMSG`, `STMSG`, `HOLD`/`PIN` (job storage, later, maybe), firmware or NVRAM changes. These are the primitives used against printers (the PRET toolkit lists them).
- **Passthrough files** (the user prints a ready `.ps`/`.pcl`/`.prn`, or a PDF that goes out unchanged): the whole file is scanned before sending, as a heuristic guard that is explicitly not a sandbox (PostScript is Turing-complete): an allow-list for PJL, "anything that can hide code" for PostScript, a grammar walk for PCL 5, UEL and `@PJL` anywhere (PDF too), each UEL segment in its own language. Findings are *control* (named device operations) or *dynamic code* (the printer would run arbitrary PostScript). **Policy (changed after review 2): by default both are only a warning and the file is sent**; the warning can be switched off (the scanner then does not run); an opt-in strict mode restores the earlier policy (control refused unless `--allow-printer-control`, dynamic code needs `--allow-dynamic-ps` or the GUI dialog). The threat model is unchanged: the user decides what their own printer is sent. What it checks, its limits and the measured false positives: [SCANNER.md](SCANNER.md). The real protection is to print PDF or images (rendered here) or to restrict the printer.
- A future "expert mode" (write commands, the file system, settings) is **not** built. **[default assumed 2026-12-26: no PJL expert mode]**

### 5.5 Privacy

Job names contain file names; option "hide file names" sends `Untitled`. No analytics. Job history stores names and printer, not content; clearable.

## 6. UX

### 6.1 CLI (lp/lpr-like)

```
axross-printer discover [--timeout 5s] [--subnet 192.168.1.0/24] [--usb] [--json]
axross-printer add NAME URI|--usb ID [--language pclxl] [--queue raw]   # save a printer
axross-printer printers                                                  # saved list
axross-printer info   -P PRINTER          # make/model, IPP version, formats, resolutions, media, features
axross-printer status -P PRINTER          # state, reasons, supplies, page count, queue
axross-printer print FILE... -P PRINTER [--copies N] [--duplex long|short|off] [--media a4|letter|iso_a4_210x297mm]
                    [--color|--gray|--mono] [--quality draft|normal|high] [--pages 1-3,7] [--orientation ...]
                    [--scale fit|fill|none] [--format auto|pdf|pwg|urf|pclm|pclxl|pcl|ps|jpeg|text]
                    [--dry-run] [--save-raster out.pwg] [--title "..."] [--wait]
axross-printer jobs   -P PRINTER [--all]
axross-printer cancel -P PRINTER JOBID|--all-mine
axross-printer identify -P PRINTER        # Identify-Printer (beep/flash)
axross-printer gui [--foreground]
```

- `-P` accepts a saved name, a URI, or a discovered name. `lp`-compatible aliases are not installed by default (`axross-lp`? decide with the user).
- Exit codes: 0 sent/completed, 2 usage, 3 printer unreachable, 4 printer rejected (IPP status shown with its message), 5 trust failure, 6 conversion failed.
- `--dry-run` prints the chosen pipeline and the Validate-Job result; `--save-raster` writes the PWG/URF/PCL to a file for inspection (also the way to test without hardware).
- Output: human text by default, `--json` for scripts. No colour when not a TTY.
- GUI start from a terminal detaches unless `--foreground`/`-F`/`--debug`; every other subcommand stays in the foreground.

### 6.2 GUI (egui/eframe 0.37)

- Look: the Hallmark "Console" tokens of wifi-manager (`crates/axross-wifi-gui/src/theme.rs`, graphite dark default, paper light, OKLCH tokens in sRGB, no shadows, no gradients). **Amber = you** (the selected printer, the Print button, your jobs); **cool blue = the instrument** (what the printer reports: state, supplies, queue). Proportional font for what a person reads, monospace for what the printer reports (state reasons, URIs, IDs). Supply bars use the printer's `marker-colors` (clamped for contrast on both palettes) with the percentage as text.
- Layout:
  - Left: printer list (saved + discovered + USB), status dot (idle/printing/stopped/offline by `printer-state` + reasons), name, transport badge (`IPPS`, `IPP`, `RAW`, `LPD`, `USB`).
  - Centre: selected printer: status line, supplies (marker-levels or SNMP), media loaded, queue (printer's jobs via Get-Jobs, our history), Identify, Test page.
  - Print dialog (drag a file or File > Print): preview of the first pages (rendered through the same engine at low resolution, cached), page range, copies, duplex, media, colour/gray, quality, scaling, orientation; "What will be sent" line (format + resolution) from the planner; Print button amber.
  - Add flow: discovered list (mDNS), "By address" (host or URI, probe on a worker with live result), "USB" list with the 1284 identity, then capability probe and an optional test page; trust dialog for IPPS pins.
- Rules: all I/O on worker threads with cancel tokens; the UI thread only reads the latest snapshot; every dialog shows progress and a Cancel; errors are inline messages, never modal blockers; a hard test: opening the GUI with an unreachable/hanging printer in the list must not delay the first frame.
- Shared plumbing: diag (log, crash.log, USR1 dump, stall watchdog), detach, desktop-entry opt-in, logo family, window icon, app_id `axross-printer`.
- Accessibility/i18n: English first; strings in a table so `de` can follow like axross.

## 7. Platform matrix

| | Linux | macOS | Windows |
|---|---|---|---|
| IPP / IPPS (network) | yes | yes | yes |
| Raw 9100, LPD (network) | yes (LPD privileged source port only as root/cap) | yes (same) | yes (no privilege issue) |
| mDNS discovery | yes (own sockets; coexists with avahi via SO_REUSEPORT) | yes (coexists with mDNSResponder) | yes (Windows 10+ DNS client also uses 5353; mdns-sd works but behaviour needs CI check) |
| SNMP | yes | yes | yes |
| USB classic (7/1/1-2) | `/dev/usb/lp*` or nusb | nusb (IOKit), hardware check needed | `usbprint` device interface (CreateFile/WriteFile); no WinUSB |
| IPP-USB (7/1/4) | nusb or the `ipp-usb` daemon | nusb | via the device's own network/WSD address; direct = not practical |
| Keyring | secret-service | Keychain | Credential Manager |
| GUI | wgpu/glow via eframe, X11+Wayland | yes | yes |
| Builds in this sandbox | yes | CI only | CI only |

## 8. Test strategy

- **Codec and protocol layers** (unit + property): IPP encode/decode round trips; recorded `Get-Printer-Attributes` responses from real devices as fixtures in `fixtures/printers/*.ipp` (+ a JSON of the expected `Capabilities`), including weird ones (HP, Brother, Canon, Epson, Xerox, Samsung, Kyocera, Ricoh, Lexmark, CUPS/ippeveprinter, Mopria PDF-only, URF-only). Source of public fixtures: OpenPrinting/ippsample and CUPS test data (https://github.com/istopwg/ippsample, https://github.com/OpenPrinting/cups); the user's own printers via `axross-printer info --save-fixture` (strips serials, MACs, hostnames).
- **Fake servers** (`axross-printer-testkit`, loopback, no root):
  - fake IPP printer (HTTP+IPP, plain and TLS with a generated self-signed cert, configurable attributes, auth, chunking quirks, 100-continue, slow/stall/abort/garbage modes, job state machine);
  - fake LPD (checks the control file, ack sequence, source port rules);
  - fake 9100 listener (captures bytes, replies to PJL INFO / USTATUS from a table);
  - fake SNMP agent (UDP, Printer-MIB table);
  - fake USB device behind the `UsbTransport` trait, and an ipp-usb-style HTTP-over-bulk fake.
- **Conformance**: in CI (Linux), run `ippeveprinter` / ippsample `ippserver` (built from source, Apache-2.0, a test tool only) and drive our client through the `ipptool` test files; print jobs in PWG/URF to it and check the captured output with its own decoder.
- **Encoders**: golden files per encoder produced by an independent reader (our own spec-based decoder test helper plus the CUPS raster reader in CI), byte-exact headers, round-trip pixel equality (decode what we encode), randomised sizes (1x1, width not byte-aligned, 1/8/16 bit, odd line repeats), and the 100% run-length corner cases. PCL XL and PCL 5: verify with our own decoder and on a real printer before 0.1.0; no GPL/AGPL oracle in the repo or CI.
- **Render**: a small PDF corpus (text, vector, images, transparency, rotated pages, encrypted-with-empty-password, hostile/huge) checked for size, non-blank, and time budget; hostile PDFs must hit the budget, not hang.
- **Security tests**: fuzz targets (5.2), deterministic mutation tests, TOFU tests (first use, same cert, changed cert, expired cert, no SAN), credential-never-in-clear tests (fake server asserts it never sees a Basic header on plain HTTP), PJL builder tests (injection characters rejected, no forbidden command can be built), passthrough scanner tests with known malicious PJL/PS samples.
- **No-freeze regression** (release-blocking): GUI headless harness with a hanging printer; CLI `status` against a black-hole address returns within the timeout.
- **Hardware**: a manual checklist run on real printers before any release (network IPP, IPPS with self-signed, raw 9100, LPD, USB on each OS). We have none in the sandbox; the user's printers and the model list are an open question.
- CI: ubuntu/macos/windows; clippy as annotations (buddy's `clippy_annotate.py`); gate; fuzz smoke run per PR; nightly fuzzing optional.

## 9. Phases

**P0 (first release line, 0.1.0-pre)**
1. core, ipp (codec, HTTP, TLS+TOFU, operations), raw (9100 + PJL status/job wrapper), testkit with fake IPP and 9100.
2. discover: mDNS + manual URI + SNMP status.
3. render: PDF (hayro), JPEG/PNG, text; raster: PWG Raster + URF + PCLm; PDF passthrough and image-to-PDF.
4. engine (planner, job runner, budgets), **CLI complete** (`discover info status print jobs cancel identify add printers`).
5. then the GUI: list, status/supplies, print dialog with preview, queue, add flow, theme, detach, diag, icons.
6. Review rounds, gate, fuzzing, hardware checklist.

**P1**
- LPD client; PCL XL and PCL 5 and PostScript encoders (+ language probe via SNMP/PJL for raw printers); USB: Linux first (usblp + nusb), then Windows usbprint, then macOS nusb; IPP-USB via nusb; Digest auth; quirks database; `--save-raster` tooling.

**P2**
- SVG, TIFF/WebP/GIF input, WSD discovery, SNMPv3, banded rendering for large pages, pdfium feature, OS-roots trust mode, job storage/PIN (only if you want it), localisation, Android (not planned), packaging for every channel (distro-native, brew, winget, scoop, flatpak) once released.

## 10. Risks

| Risk | Effect | Mitigation |
|---|---|---|
| No printers in the sandbox; USB path unverifiable | Bugs that only appear on hardware | Fake transports for logic; hardware checklist; the user's printers; mark USB macOS/Windows "experimental" until tested |
| hayro is pre-1.0 and self-declares robustness gaps | Wrong render, timeout/OOM on hostile PDFs | Worker with budgets, optional child process, exact pin, pdfium feature as a fallback, PDF passthrough whenever the printer takes PDF (the common case) |
| Printers' IPP/HTTP quirks (bad chunking, 100-continue, no keep-alive, wrong lengths) | Failed prints | Own lenient-but-bounded client; recorded fixtures; quirks table |
| Self-signed TLS with old keys/protocols | `ipps://` fails on old printers | Pinning; explicit visible plain-IPP fallback; document the limit |
| PCL XL/PCL spec availability; no oracle that is licence-clean | Encoder bugs | Own decoder, real printers; keep the P1 scope to raster-only streams |
| Host-based/GDI/SPL printers | Cannot print at all | State clearly; "unsupported language" message with the 1284 ID |
| Print quality: raster at fixed dpi, no vendor colour tables | Lower quality than vendor drivers | Prefer PDF passthrough; sRGB; offer resolutions the printer lists |
| Security of printer control languages (PJL/PS) | Abuse via crafted files | Allow-list builder, passthrough scanner, no expert mode |
| Supply chain: 31 new packages (hayro family dominates), young releases (mdns-sd 0.23.1, nusb 0.2.10) | Review effort, 14-day rule | Full .crate review per package, pin older versions if too young, document exceptions per version |
| OS differences: mDNS on Windows, privileged LPD ports, Linux USB permissions, macOS entitlements | Works on one OS only | CI matrix, udev rule, clear error texts, no root |
| Scope creep (fax, scan, firmware, admin) | Never ships | Printing + read-only status only; scanning/eSCL is a different tool |

## 11. Open questions for the user

1. **Printers for testing.** Which models do you have (network and USB), and may I record their `Get-Printer-Attributes` as public fixtures (sanitised)? Are any of them raw-only or GDI-only?
2. **Name and scope of the CLI**: ship `lp`/`lpr`-compatible aliases (opt-in, e.g. `axross-printer lp`), or keep our own verbs only?
3. **Network hosts for verification**: allow `www.rfc-editor.org`, `ftp.pwg.org`/`www.pwg.org` (and `www.usb.org`) so I can verify the protocol constants against the texts before coding?
4. **PDF engine**: OK with hayro (pure Rust, pre-1.0) as the only renderer in P0 and pdfium as an optional feature with a pinned-SHA binary later, or do you want pdfium as default for quality?
5. **mDNS and USB crates**: accept `mdns-sd` and `nusb` (both young; I would pin the newest release older than 14 days), or write our own mDNS browser (about 400 lines) to avoid the dependency?
6. **PJL expert mode**: confirm that there is none in P0-P2 (no file system, NVRAM, config writes). Should a labelled expert mode ever come, in CLI only?
7. **Windows USB**: OK with the `usbprint` device-interface route (WriteFile to the USB printer port, no spooler), with IPP-USB on Windows via the network address only?
8. **Passthrough strictness**: refuse printer-control content in user-supplied PS/PCL files by default (my plan), with `--allow-printer-control` as the override?
9. **TLS fallback**: when `ipps://` cannot be negotiated (old printer), is a visible, per-printer opt-in to plain `ipp://` acceptable, or should it be refused?
10. **Hosting and release scope**: the same channels as the other Rust tools (GitHub signed release, crates.io, distro packages) when the time comes, and a PDF-only 0.1.0 (IPP + 9100, PWG/URF, CLI first) before the GUI?
11. **Test tools**: OK to build CUPS `ippeveprinter`/`ipptool` and ippsample from source in CI as test oracles (Apache-2.0, not linked, not shipped)?
12. **Logo and name**: `axross-printer` fine; any preference for the logo motif in the family (the GUI icon work follows the preview-first rule)?

## 12. Decisions and defaults (2026-12-26), and what 0.1.0 is

User answers (project notes 2026-12-26): test printers exist for later hardware checks (network IPP/AirPrint, network raw 9100/PJL, USB); `mdns-sd` and `nusb` are pinned to the newest release at least 14 days old (**mdns-sd 0.22.1**, 2026-12-02, and **nusb 0.2.9**, 2026-10-24; today's 0.23.1 and 0.2.10 are younger; `pdf-writer` is 0.15.0 for the same reason); plain `ipp://` only as a per-printer opt-in with a warning, `ipps://` with TOFU pinning by default; 0.1.0 has the CLI **and** the GUI together.

Defaults assumed where the questions were not answered (each marked **[default assumed]** above):
- own verbs only, no `lp`/`lpr` aliases (open question 2);
- no PJL expert mode, ever in P0-P2 (open question 6);
- printer-control content in user-supplied PS/PCL is refused unless `--allow-printer-control` (open question 8);
- hayro alone for PDF in 0.1.0, no pdfium feature (open question 4).

What 0.1.0 contains compared with the plan of section 9:
- All of P0, plus from P1: LPD, PCL XL, PCL 5 (monochrome), PostScript level 2, USB (Linux lp and nusb, Windows usbprint, macOS nusb), SNMP status, the GUI.
- Left out: IPP-USB, Digest auth, the quirks table (`--format` and the profile cover it for now), WSD, SMB, banded rendering (pages are rendered whole under a pixel budget, one page at a time), SVG/TIFF/WebP/GIF input, pdfium, SNMPv3, OS-roots trust mode.
- Resolved open questions: 1 (printers: yes, later), 5 (crates: yes, aged pins), 7 (Windows USB: `usbprint`), 9 (plain ipp: per-printer opt-in), 10 (CLI and GUI together), 11 (CUPS/ippsample as CI test tools, not built in the sandbox).
- The protocol constants the design marked **[verify]**: PWG Raster and URF were checked against CUPS' `cups/raster-stream.c` and its reference files (byte-exact); PCL XL tags against the PCLParaphernalia tables; RFC 8010/8011/1179/3805 and the USB printer class were **not** re-read (the hosts were not reachable): IPP, LPD and USB follow the specs as known, the Printer-MIB OIDs and the interpreter family numbers are still **[verify]**.
- Differences from the plan, by design: the `diag` and `desktop-entry` kit files live in two tiny crates (`axross-printer-diag`, `axross-printer-desktop`) whose `lib` path is the byte-identical copy (kit.lock); the testkit's fake servers are a crate that is never shipped; encoders take a page iterator so memory stays at one page.
