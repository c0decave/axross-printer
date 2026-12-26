# The passthrough scanner: what it is, what it finds, what it cannot

Applies to files that axross-printer sends **as they are**: a ready `.ps`, `.pcl`,
`.prn`, PCL XL, PWG or URF file, and a PDF (or any file) that goes to the printer
unchanged. Files that the tool converts itself (images, text, a PDF that is rendered
to raster) never reach the printer as the user wrote them and are not scanned.

## It is a heuristic guard, not a sandbox

PostScript is Turing-complete. It can build, decode and run any program at run time,
so **no scanner can prove that a PostScript file is harmless**, and a blocklist of
dangerous operators can never be complete. The scanner is therefore a guard for files
the **user chooses to send raw**: it works the other way round (an allow-list for PJL;
"anything that can hide code is suspicious" for PostScript), it reduces the accident
and the lazy attack, and it says so when it refuses. It does not stop a determined
attacker who controls the file **and** can make the user pass `--allow-printer-control`,
and it cannot know what a particular printer's firmware does with a data stream.

What really protects: print PDF or images (the tool renders them to raster itself, the
printer never sees the author's program), or restrict the printer (disable raw
ports, PJL file system access, set the PJL/PostScript passwords).

A suspicious file is refused with the first finding and its byte offset, and with the
way out: `--allow-printer-control` (CLI only; the GUI has no such switch).

## What is looked at

The **whole file**, not a prefix, in segments:

* Every `UEL` (`ESC%-12345X`) starts a new segment. The segment's language is the one
  its `@PJL ENTER LANGUAGE=` line names, else the one the data looks like (`%!` PostScript,
  `) HP-PCL XL` PCL XL, `%PDF` PDF, `ESC` PCL). A PCL file that switches to PostScript by
  PJL or UEL gets that segment scanned **as PostScript**.
* A `%!PS` line at the start of a line **anywhere** in PCL or unknown data is scanned as
  PostScript from there (printers that detect the language themselves switch there).
* `@PJL` at the start of a line (spaces allowed, or right after a UEL), in any case,
  **anywhere in any file**, PDF included: some printers parse UEL and PJL inside a data
  stream they otherwise treat as PDF.

### PJL: an allow-list

Allowed: `JOB` (`NAME`, `START`, `END`, `DISPLAY`), `EOJ`, `ENTER LANGUAGE=`, `COMMENT`,
the read-only `INFO`, `INQUIRE`, `ECHO`, `USTATUS`, `USTATUSOFF`, and `SET` of these
variables: `COPIES QTY DUPLEX BINDING PAPER PAPERLENGTH PAPERWIDTH ORIENTATION
RENDERMODE RESOLUTION ECONOMODE RET DENSITY MANUALFEED OUTBIN MEDIASOURCE MEDIATYPE
PLANESINUSE JOBNAME JOBATTR PLEX PAGEPROTECT` and `SET LPARM:<lang> SYMSET |
FONTSOURCE | FONTNUMBER | PITCH | PTSIZE | FORMLINES | LINETERMINATION | PRTPSERRS`.
Everything else is refused: `DEFAULT`, `INITIALIZE`, `FSDOWNLOAD`, `FSUPLOAD`,
`FSDELETE`, `FSDIRLIST`, `FSQUERY`, `FSMKDIR`, `DMCMD`, `OPMSG`, `RDYMSG`, `SET` of
anything not listed (`PASSWORD`, `SERVICEMODE`, ...), disk and NVRAM commands.

### PostScript: anything that can hide code or reach the printer is suspicious

The file is tokenised (comments, strings with escapes, hex, ASCII85, names, procedures).
Suspicious:

* `cvx`, `cvn`, `eexec`, `token`, `run`, `runlibfile`, `quit`, and `exec` on anything but a
  procedure literal: they make data executable or parse it. This covers the review's
  bypasses: `<7365...> cvn cvx exec`, `currentfile /ASCIIHexDecode filter cvx exec`,
  `(\163etsystemparams) token pop exec`, `(%os%x) run`.
* `currentfile` used for anything but the source of an `/ASCII85Decode` or
  `/ASCIIHexDecode` filter (the usual way to embed image data). A raw `readstring`
  from the job stream hides where the data ends, so it is suspicious.
* Operators that change the printer: `setsystemparams setdevparams setpassword
  exitserver startjob initializedisk deletefile renamefile filenameforall setprintername
  setsccbatch setsccinteractive sethardwareiomode setdostartpage setidlefonts
  setrealtime serverdict`, anywhere in the file, **strings, comments and data included**
  (a program can build a name out of a string; the words are rare in real text).
* Writes to `statusdict`, `systemdict`, `serverdict` (`put`, `def`, `store`, `undef`;
  `systemdict begin`), any name containing `password`.
* Device names: strings like `(%Disk0%...)`, `(%Flash%...)`, `(%Rom%...)`, `(%hdd%`, `(%os%`,
  `(%nvram%`, ... in any case; `file` with a write or append mode, or a mode that is not a
  literal.
* Binary data inside the text (control bytes the tokeniser cannot follow), an unterminated
  string, and "encoded data" that is not data (a block after an ASCII85 filter that holds
  short separate words, operator names or device names: code that uses the alphabet).

A block of ASCII85 or hex data of a filter on `currentfile` is recognised (it sits on
lines of its own, only the characters of the encoding, up to `~>` or `>`), skipped by the
tokeniser, and searched for the long operator names above.

### PCL 5

The escape sequence grammar is parsed (parameterised, combined commands, binary data
lengths), and sequences that change permanent printer state are suspicious: `ESC*c0F`,
`2F`, `3F`, `5F` (delete fonts, make permanent), `ESC&f6X`, `8X`, `10X` (delete macros,
make permanent) and `ESC&b#W` (configuration).

## What it cannot do (known limits)

* It cannot prove anything harmless. It finds the patterns above; a program that
  computes its dangerous operator names without `cvn`, `cvx`, `token`, `run`, `eexec`,
  or that depends on something the printer's firmware does outside the PostScript
  language, is not recognised. No interpreter is run.
* **False positives are expected on real PostScript**: embedded Type 1 fonts (`eexec`:
  `dvips` and Word PostScript with downloaded fonts), Ghostscript `ps2write` output
  (`cvx exec` prologs), old Level 1 drivers (`statusdict /manualfeed true put`), binary
  communication protocol files, and programmer's text that prints words like `cvx` or
  `deletefile`. Such files are refused with a message that names the first finding; send
  them with `--allow-printer-control` if you trust them, or convert them to PDF first.
* A file with an ASCII85 block whose lines are all shorter than eight characters is not
  recognised as data (and is then read as PostScript: usually a false positive, never a
  hole).
* Compressed data (a PDF's streams) is not decompressed or searched. UEL and PJL in a PDF
  are found only as plain bytes.
* The scan is time-linear (a 75 MB mixed corpus in a few seconds in a debug build); it
  stops at 50 findings.

## Measured false positives

`cargo test -p axross-printer-engine --test scan_corpus -- --nocapture` prints them.
Clean corpus (58 files, 4.1 MB): the output of our own encoders (PostScript, PCL 5, PCL XL,
PWG Raster, URF, PCLm in all pixel formats, noisy data, with and without PJL framing), HP PCL
driver framing, a Ghostscript `ljet4` start, a PCL XL header, CUPS `pstops`/Adobe Level 2
`setpagedevice` features, poppler `pdftops` and cairo style PostScript, PostScript that
prints the words `run`, `token`, `exec`, `quit`, PDFs, text: **0 flagged**. A 76 MB noisy
raster (PCL XL and PCL 5): 0 flagged. The "refused by design" set (embedded font through
`eexec`, `cvx exec` prologs, `statusdict ... put`, program text with operator names,
`readstring` from the job stream): 5 of 5 refused. Real files: the 11 example PostScript, EPS and PDF files of the Ghostscript repository
(`tiger.eps`, `golfer.eps`, `escher.ps`, `vasarely.ps`, `annots.pdf`, ...; not stored here,
`AXP_REAL_FILES=DIR cargo test -p axross-printer-engine --test scan_corpus real_world -- --ignored --nocapture`):
0 flagged. These numbers measure files written from public documentation, our own encoders
and a few dozen real files, not the files of the world: expect more false positives on
PostScript from other sources.

## Tests

* `crates/axross-printer-engine/src/scan.rs`: the bypasses of review 1 (hex `cvn cvx exec`,
  `filter cvx exec`, PCL over 4 KB then PJL then PostScript, PostScript without `%!PS`, a
  PDF with UEL and PJL, the missing operators, device names in several spellings, PCL state
  changes), desynchronisation attempts, speed.
* `crates/axross-printer-engine/tests/scan_corpus.rs`: the corpus above.
* `crates/axross-printer-engine/tests/e2e.rs`: refusal and the override through the whole
  pipeline.
