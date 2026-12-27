# The passthrough scanner: what it is, what it finds, what it cannot

Applies (by default as a warning, see "The policy" below) to files that axross-printer sends **as they are**: a ready `.ps`, `.pcl`,
`.prn`, PCL XL, PWG or URF file, and a PDF (or any file) that goes to the printer
unchanged. Files that the tool converts itself (images, text, a PDF that is rendered
to raster) never reach the printer as the user wrote them and are not scanned.

## Threat model, in one page

**What is attacked.** A printer runs the PostScript, PJL and PCL it is sent. A file you
are given can use them to change the printer (set a password, write its disk, change
its network settings, leave data behind for the next user), or to make the printer
run a program of the author's choice. The user wants to print the file, not to hand
the printer to its author.

**What a scanner can honestly promise.** PostScript is Turing-complete. A program can
build any operator name at run time, walk `systemdict`, patch a procedure with `put`,
or decode its own code from data. **No scanner can prove a PostScript file harmless**,
and a list of forbidden operators always loses. So the scanner does not try to be a
blocklist. It sorts what it finds into two classes and says which is which.

| Class | What it is | What happens |
|---|---|---|
| **Control** (hard) | A *named* device operation in plain text: PJL outside the allow-list (file system, `DEFAULT`, `INITIALIZE`, ...), `setsystemparams`, `setdevparams`, `setpassword`, `startjob`, `exitserver`, `deletefile`, `filenameforall`, a file on `%disk` / `%flash` / `%rom` / `%os` / ..., a file opened for writing, PCL escapes that change permanent state | A **warning** ("this file contains commands that control the printer itself"), the file is sent. In strict mode: refused; only `--allow-printer-control` (CLI) lifts it, the GUI never sends it, `--allow-dynamic-ps` does **not** lift it. |
| **Dynamic code** | PostScript that builds or looks up code while it runs, so the scanner cannot say what it does (details below), or a page language the scanner does not know | A **warning** ("the printer will run PostScript from this file that cannot be checked in advance"), the file is sent. In strict mode: CLI refused with the reasons, sent for this one job with `--allow-dynamic-ps`; GUI a confirmation dialog that lists the reasons, the safe button ("Do not send") is the default, the other is "Send anyway (this file only)" (in a batch also "... and all remaining files"). |

### The policy: warn by default, strict on request

The scanner never blocks by default. **The threat model above is unchanged**: it is
the *policy* that moved, because the user decides what their own printer is sent.

| Mode | Setting | What happens to a finding |
|---|---|---|
| **Warn** (default) | nothing to set | A warning with the reasons; the file is sent. CLI: `warning:` lines on stderr, the number of warnings in the output, exit code 0 if the job went through. GUI: a banner with a "details" link in the print dialog and in the file's row of a batch; never a dialog that stops the job, a batch is never paused. |
| **Off** | Settings: "Warn about printer-control commands and code that cannot be checked" off; `settings.toml`: `scan_warnings = false`; one run: `--no-scan-warnings` | The scanner does not run (it costs nothing), no warning is shown. |
| **Strict** (opt-in) | Settings: "Refuse files with printer-control commands"; `settings.toml`: `strict_scan = true`; one run: `--strict-scan` | The old behaviour: *control* is refused, *dynamic code* needs the per-job agreement. `--allow-printer-control` and `--allow-dynamic-ps` mean something only here; in the other modes they are accepted and do nothing. |

The settings file is `settings.toml` in the configuration folder; the CLI's flags override
it for one run (`--strict-scan` together with `--no-scan-warnings` is a usage error).

Many ordinary printer drivers write dynamic code, so it is not proof of an attack. It is
a statement that the file is not just a page description.

### What is reliable

* A **named** dangerous operation, device name or PJL command in the **plain text** of the
  file is found wherever it stands: in code, in a string, in a comment, in a block the
  tokeniser skipped, in a segment after any number of UEL sequences, in a PostScript
  program that sits inside PCL data, a PDF or a KPDL/BR-Script segment. The tokeniser can
  be desynchronised by a program that reads the job stream (it is, deliberately, by
  `currentfile ... readstring` in a DSC document): the check for these words does not
  depend on the tokeniser.
* PJL is checked against an allow-list, line by line; anything else is refused.
* PCL 5 escape sequences that delete or make fonts and macros permanent, or configure
  the printer, are found by a walk of the escape grammar.
* The scan is linear in the size of the file and bounded (50 findings, 100000 UEL).

### What is best effort

* **Dynamic code is recognised by patterns**, and a determined author can write a program
  that reaches an operator by a path none of them covers. The patterns are:
  * `dictstack`, `execuserobject`, `internaldict`, `token`, `run`, `cvn` of a name that is
    then looked up, `cvx` on anything but a literal array/procedure, `exec` on anything but
    a procedure literal, `stopped` on a computed object, `load` / `where` of a name built
    from a string, `get` from `systemdict`/`statusdict` with a computed key;
  * `forall` over `systemdict`, `statusdict`, `currentdict` (a dictionary walk reaches every
    operator), and `put` / `putinterval` into a procedure that was defined earlier
    (patched code);
  * writes into `systemdict` or `statusdict` outside a short list of driver settings;
  * `quit` at the top level, `eexec` outside a font resource, `runlibfile` outside a DSC (inside one only with a plain literal file name that is not a `Sys/` startup file or a device path, or the `... cvs runlibfile` form real drivers use)
    document, reads of the job stream (`currentfile`) other than the ASCII85/ASCIIHex
    filter that carries image data;
  * binary tokens (bytes 0x80 to 0x9f outside strings and comments), control bytes inside the
    program, an unterminated string, and "encoded data" that is really words;
  * a PJL language the scanner does not know (scanned as PostScript *and* PCL, with no
    idiom allowed), `/Subtype /PS` in a PDF, a PostScript program inside a PDF.
* **Idioms of real drivers are allowed** when the document is DSC-conforming (`%!PS-Adobe-`)
  and the language is not an unknown one: `{version cvx exec} stopped`, `get exec` of a
  literal key (`systemdict /languagelevel get exec`, `statusdict /setpage get exec`,
  `/key 2 copy known {get exec}`), `[ ... ] cvx`, `currentfile cvx exec` (the rest of the
  file is read in the clear, by the scanner too), `quit` inside a procedure
  (Microsoft's `FatalErrorIf`), `runlibfile`, a Type 1 font in `%%BeginResource: font` or
  `%%BeginFont` (below), reading the job stream with the document's own procedures
  (`currentfile buf readline`, Adobe Illustrator prologs), `statusdict` settings such as
  `manualfeed`. **This list is a statement of provenance, not of safety**: a file can forge
  a DSC header and then use the same idioms, so a clean result of such a file means "no known
  pattern", never "harmless".
* An embedded **Type 1 font** (`currentfile eexec` in a font resource) is decrypted with
  the public cipher of the font format. In the plain text the named operations and
  device names are refused, and `cvx`, `cvn`, `token`, `dictstack`, `runlibfile` are dynamic
  code. The decrypted part runs to the end of the data (a printer decrypts everything after `eexec` until the font's own `closefile`; a run of zeros does not end it, and a `closefile` early in the text does not hide what follows). Everything else a font program can do is not checked.
* **`--as-is` is scanned too**, whatever the file type, when it goes to a raw transport (9100, LPD, USB): a text or PNG file with a UEL and PJL after the first kilobyte is a job of its own for a printer that detects the language itself. Over IPP, where the printer is told the format, a picture or text file is not scanned.
* **`--allow-printer-control` in strict mode** turns the printer-control refusal into a warning; the dynamic-code check stays.

### What is not covered (known limits)

* **When you pass `--allow-dynamic-ps` (or click "Send anyway"), the printer runs the file.**
  A program that is dynamic can reach `setsystemparams`, `startjob`, the printer's disk and
  the rest *without naming them in plain text*, and nothing here stops that. The named-operation
  refusal is a guarantee about plain text only. This is the residual risk of the override.
  Never send dynamic PostScript from a source you do not trust. Printing a PDF or an image
  does not have the problem.
* Compressed or encrypted data is not looked into: a PDF's streams, Flate / LZW / DCT data,
  an ASCII85 block (its words are searched as text, not decoded). `/Subtype /PS` and `%!PS`
  in a PDF are found only in the clear.
* How a particular printer's firmware parses a stream (what it does with a NUL, a form feed
  or a vendor language) is not known. The scanner follows the documented grammars
  (UEL, PJL, PostScript, PCL 5, DSC) and, where printers differ, takes the stricter reading
  (the first `ENTER LANGUAGE` wins as on a printer, and a later one that names PostScript or an
  unknown language is scanned too; any control byte may end a line before `@PJL`).
* No interpreter is run. Everything above was written from the language references and
  checked against fixtures, never against a printer or a PostScript interpreter.
* A DSC document may read the job stream with its own procedures (`currentfile buf readline`,
  as Adobe Illustrator prologs do). The printer then skips bytes that the scanner reads as
  program text, or the other way round: a program can use that to hide code from the
  tokeniser. Named operations are still found (that check does not use the tokeniser), but
  dynamic code can be hidden this way. Only a DSC document gets this allowance.

What really protects: print PDF or images (the tool renders them to raster itself, the
printer never sees the author's program), or restrict the printer (disable raw ports,
PJL file system access, set the PJL and PostScript passwords).

## What is looked at

The **whole file**, not a prefix, in segments:

* Every `UEL` (`ESC%-12345X`) starts a new segment. The segment's language is the one the
  **first** `@PJL ENTER LANGUAGE=` of its header names (as on a printer), else the one the
  data looks like (`%!` PostScript, `) HP-PCL XL` PCL XL, `%PDF` PDF, `ESC` PCL). The names
  `POSTSCRIPT*`, `PS*`, `*SCRIPT*` (BR-SCRIPT3, ...), `KPDL*` are PostScript. A name the scanner
  does not know gets the strictest scan: dynamic code is reported, no driver idiom is accepted,
  and the body is scanned as PostScript and as PCL. PCL3GUI, HP-GL/2, PWG, URF and ZJ names are
  opaque raster languages (only a hidden PostScript line is looked for).
* A `%!` line (`%!PS`, `%!Adobe`, or a bare `%!`, not a font file header) at the start of
  a line **anywhere** in PCL, unknown data or a PDF is scanned as PostScript from there
  (printers that detect the language themselves switch there).
* `@PJL` at the start of a line (any control byte or spaces before it, in any case),
  **anywhere in any file**, PDF included.

### PJL: an allow-list

Allowed: `JOB` (`NAME`, `START`, `END`, `DISPLAY`), `EOJ`, `ENTER LANGUAGE=`, `COMMENT`,
the read-only `INFO`, `INQUIRE`, `ECHO`, `USTATUS`, `USTATUSOFF`, and `SET` of these
variables: `COPIES QTY DUPLEX BINDING PAPER PAPERLENGTH PAPERWIDTH ORIENTATION
RENDERMODE RESOLUTION ECONOMODE RET DENSITY MANUALFEED OUTBIN MEDIASOURCE MEDIATYPE
PLANESINUSE JOBNAME JOBATTR PLEX PAGEPROTECT USERNAME STRINGCODESET HOLD HOLDKEY COLORMODE
SORT STAPLE PUNCH` and `SET LPARM:<lang> SYMSET | FONTSOURCE | FONTNUMBER | PITCH | PTSIZE |
FORMLINES | LINETERMINATION | PRTPSERRS`. Everything else is refused: `DEFAULT`, `INITIALIZE`,
`FSDOWNLOAD`, `FSUPLOAD`, `FSDELETE`, `FSDIRLIST`, `FSQUERY`, `FSMKDIR`, `DMCMD`, `OPMSG`,
`RDYMSG`, `SET` of anything not listed (`PASSWORD`, `SERVICEMODE`, ...), disk and NVRAM
commands. The variables added in round 2 are those that HP, Xerox and Ricoh drivers are known
to send; they were not checked against real driver output.

### PCL 5

The escape sequence grammar is parsed (parameterised sequences, combined commands, binary data
lengths), and sequences that change permanent printer state are Control findings: `ESC*c0F`,
`2F`, `3F`, `5F` (delete fonts, make permanent), `ESC&f6X`, `8X`, `10X` (delete macros,
make permanent) and `ESC&b#W` (configuration).

## Measured

`cargo test -p axross-printer-engine --test scan_corpus -- --nocapture` prints these.

| Set | Files | Result |
|---|---|---|
| Our own encoders (PostScript, PCL 5, PCL XL, PWG, URF, PCLm, all pixel formats, noise, with and without PJL) and hand-written HP/CUPS/poppler/cairo/Ghostscript starts, PDFs, text | 58 | 0 flagged |
| Driver idioms rebuilt from the formats (below), incl. real Type 1 fonts made with the eexec cipher, binary and hex | 7 | 0 flagged |
| **PostScript and EPS files found on the build machine** (Tk's `logo.eps` and `pwrdLogo.eps`, vim's `prolog.ps`, `cidfont.ps` and 31 encoding files) | **35** | **0 flagged** (round 2 had 4 flagged) |
| Dynamic code, among them the review's bypass probes `ps1` (dictstack plus a patched procedure), `ps2` (`stopped` on a computed object), `ps3` (`systemdict forall`), binary tokens, PDF PS XObjects, an unknown language | 20 | 20 flagged **as dynamic code**, none as control |
| Named device operations (incl. first `ENTER LANGUAGE`, KPDL3, BR-SCRIPT3, an operator inside an embedded font, PJL after a form feed) | 10 | 10 flagged as control |
| A 76 MB noisy raster (PCL XL, PCL 5) | 2 | 0 flagged, about 2 s in a debug build |

The "driver idioms" are **reconstructions** of Microsoft PSCRIPT5, Adobe level-check and Distiller,
CUPS, Ghostscript `ps2write` and Level 1 `statusdict` prologs from the formats and from what the
idioms are known to look like. **No real driver output was available**: expect false positives on
PostScript from other sources, and check the idiom list against real Windows `.prn` and
Distiller files before 0.1.0 is called done. The 35 real files are small prologs and logos; they
are a floor, not a sample of the world.

## Tests

* `crates/axross-printer-engine/src/scan.rs`: the bypasses of rounds 1 and 2, the idiom gate,
  language handling, binary tokens, desynchronisation attempts, speed.
* `crates/axross-printer-engine/tests/scan_corpus.rs`: the corpora above, including the walk over
  the PostScript files of the machine it runs on.
* `crates/axross-printer-engine/tests/e2e.rs`, `crates/axross-printer-cli/tests/cli.rs`, the GUI
  tests (`ui_tests.rs`): the refusal, the warning, the per-job override and the dialog.
