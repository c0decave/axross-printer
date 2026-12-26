//! The passthrough scanner (docs/SCANNER.md): a ready-made `.ps`, `.pcl`,
//! `.prn` or PDF file that the user chooses to send as it is gets looked
//! through first.
//!
//! This is a HEURISTIC GUARD, not a sandbox. PostScript is Turing-complete,
//! so no scanner can prove a program harmless; a blocklist can never be
//! complete. The scanner therefore works the other way round:
//!
//! * PJL is checked against an ALLOW-LIST (job framing and a few harmless
//!   `SET` variables); everything else is refused.
//! * PostScript is tokenised and every construct that can hide code, reach
//!   the printer's disk or change its system parameters makes the file
//!   "suspicious": `cvx`/`cvn`/`token`/`run`/`eexec`, `exec` on data,
//!   `currentfile` used other than as the source of an ASCII85/ASCIIHex
//!   filter, writes to `statusdict`/`serverdict`/`systemdict`, device names
//!   (`%Disk`, `%Flash`, `%Rom`...), password and system-parameter operators,
//!   and binary data the tokeniser cannot follow.
//! * The WHOLE file is walked; every `UEL` (`ESC%-12345X`) starts a new
//!   segment whose language is the one `@PJL ENTER LANGUAGE=` names, or else
//!   the one the data looks like. A `%!PS` line anywhere in a non-PDF,
//!   non-PCL-XL segment is scanned as PostScript.
//! * PCL 5 escape sequences that change permanent printer state (delete or
//!   make permanent fonts and macros, the configuration command) are found.
//!
//! A suspicious file is refused unless the user passes
//! `--allow-printer-control`. False positives are expected for PostScript that
//! embeds Type 1 fonts (`eexec`) or binary image data; see docs/SCANNER.md.

/// PJL variables a job may `SET` (job scope). Everything else is refused.
const SET_ALLOWED: &[&str] = &[
    "COPIES",
    "QTY",
    "DUPLEX",
    "BINDING",
    "PAPER",
    "PAPERLENGTH",
    "PAPERWIDTH",
    "ORIENTATION",
    "RENDERMODE",
    "RESOLUTION",
    "ECONOMODE",
    "RET",
    "DENSITY",
    "MANUALFEED",
    "OUTBIN",
    "MEDIASOURCE",
    "MEDIATYPE",
    "PLANESINUSE",
    "JOBNAME",
    "JOBATTR",
    "PLEX",
    "PAGEPROTECT",
];

/// `@PJL SET LPARM:<language> <name>=` names a job may set.
const LPARM_ALLOWED: &[&str] =
    &["SYMSET", "FONTSOURCE", "FONTNUMBER", "PITCH", "PTSIZE", "FORMLINES", "LINETERMINATION", "PRTPSERRS"];

/// PJL commands that only frame a job or ask a question.
const PJL_ALLOWED: &[&str] = &["JOB", "EOJ", "ENTER", "COMMENT", "INFO", "INQUIRE", "ECHO", "USTATUS", "USTATUSOFF"];

/// PostScript names that are refused wherever they stand (as an operator, as a
/// literal name, or as a bare word in any text the tokeniser cannot follow).
const PS_HARD: &[&str] = &[
    "setsystemparams",
    "setdevparams",
    "setpassword",
    "exitserver",
    "startjob",
    "initializedisk",
    "deletefile",
    "renamefile",
    "filenameforall",
    "setprintername",
    "setsccbatch",
    "setsccinteractive",
    "sethardwareiomode",
    "setdostartpage",
    "setidlefonts",
    "setrealtime",
    "runlibfile",
    "cvx",
    "cvn",
    "eexec",
    "serverdict",
];

/// Names that are only suspicious as tokens of the program (the words are far
/// too common in printed text to look for them in strings and comments).
const PS_SOFT: &[&str] = &["token", "run", "exec", "quit"];

/// Devices of a printer's storage: a string `(%Disk0%...)` names one.
const PS_DEVICES: &[&str] = &["disk", "flash", "rom", "hdd", "hd", "os", "nvram", "ram", "card", "usb", "sd", "boot"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub offset: usize,
    pub what: String,
}

const UEL: &[u8] = b"\x1b%-12345X";
const MAX_FINDINGS: usize = 50;

struct Out {
    v: Vec<Finding>,
}

impl Out {
    fn add(&mut self, offset: usize, what: impl Into<String>) {
        if self.v.len() <= MAX_FINDINGS {
            self.v.push(Finding { offset, what: what.into() });
        }
    }
    fn full(&self) -> bool {
        self.v.len() > MAX_FINDINGS
    }
}

/// Look through a whole job. Empty result: nothing suspicious was found (that
/// is NOT a promise that the job is harmless).
pub fn scan(data: &[u8]) -> Vec<Finding> {
    let mut out = Out { v: Vec::new() };
    scan_pjl(data, &mut out);
    // segments between UELs; each has its own language
    let mut starts = vec![(0usize, 0usize)];
    let mut i = 0;
    while let Some(p) = find(data, UEL, i) {
        starts.push((p + UEL.len(), p));
        i = p + UEL.len();
        if starts.len() > 100_000 {
            out.add(p, "more than 100000 UEL (printer reset) sequences");
            break;
        }
    }
    for (k, &(s, _)) in starts.iter().enumerate() {
        let e = starts.get(k + 1).map(|x| x.1).unwrap_or(data.len());
        if s < e {
            scan_segment(&data[s..e], s, &mut out);
        }
        if out.full() {
            break;
        }
    }
    out.v
}

// ---------------------------------------------------------------- PJL

fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n' | 0x0c | 0)
}

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// All `@PJL` statements at the start of a line (or right after a UEL), in
/// any case, anywhere in the file.
fn scan_pjl(data: &[u8], out: &mut Out) {
    let mut i = 0;
    while let Some(p) = find_pjl(data, i) {
        i = p + 4;
        if !at_line_start(data, p) {
            continue;
        }
        let end =
            data[p..].iter().position(|&c| c == b'\n' || c == b'\r' || c == 0x1b).map(|e| p + e).unwrap_or(data.len());
        let stmt = &data[p + 4..end.min(p + 4 + 1024)];
        if let Some(what) = pjl_refusal(stmt) {
            out.add(p, what);
        }
        if out.full() {
            return;
        }
    }
}

/// `@PJL` is a command only at the start of a line (spaces allowed).
fn at_line_start(data: &[u8], p: usize) -> bool {
    let mut j = p;
    while j > 0 && matches!(data[j - 1], b' ' | b'\t') {
        j -= 1;
    }
    j == 0 || matches!(data[j - 1], b'\n' | b'\r') || data[..j].ends_with(UEL)
}

/// Why this PJL statement (the text after `@PJL`) is not on the allow-list.
fn pjl_refusal(stmt: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(stmt);
    let text = text.trim();
    let mut parts = text.splitn(2, |c: char| c.is_whitespace());
    let verb = parts.next().unwrap_or("").to_ascii_uppercase();
    let rest = parts.next().unwrap_or("").trim();
    if verb.is_empty() {
        return None; // a bare "@PJL" line is a no-op
    }
    if verb.chars().any(|c| !(c.is_ascii_alphanumeric() || c == '_')) {
        return Some(format!("PJL statement with an odd command word ({})", verb.chars().take(20).collect::<String>()));
    }
    if !PJL_ALLOWED.contains(&verb.as_str()) && verb != "SET" {
        return Some(format!("PJL statement @PJL {verb} is not on the allow-list"));
    }
    match verb.as_str() {
        "SET" => {
            let var = rest.split(['=', ' ', '\t']).next().unwrap_or("").to_ascii_uppercase();
            if let Some(lang_param) = var.strip_prefix("LPARM:") {
                // `@PJL SET LPARM:PCL SYMSET=ROMAN8`
                let name = rest
                    .split_whitespace()
                    .nth(1)
                    .map(|w| w.split('=').next().unwrap_or("").to_ascii_uppercase())
                    .unwrap_or_default();
                if !LPARM_ALLOWED.contains(&name.as_str()) {
                    return Some(format!("PJL @PJL SET LPARM:{lang_param} {name} is not on the allow-list"));
                }
            } else if !SET_ALLOWED.contains(&var.as_str()) {
                return Some(format!("PJL @PJL SET {var} is not on the allow-list"));
            }
        }
        "ENTER" => {
            if !rest.to_ascii_uppercase().starts_with("LANGUAGE") {
                return Some("PJL ENTER without LANGUAGE".into());
            }
        }
        "JOB" => {
            // JOB NAME=..., START=..., END=...
            let up = rest.to_ascii_uppercase();
            let ok = up.is_empty() || ["NAME", "START", "END", "DISPLAY"].iter().any(|k| up.starts_with(k));
            if !ok {
                return Some("PJL JOB with an unknown parameter".into());
            }
        }
        _ => {}
    }
    None
}

/// `@PJL` in any case (printers do not care).
fn find_pjl(h: &[u8], from: usize) -> Option<usize> {
    let mut i = from;
    while let Some(p) = h.get(i..)?.iter().position(|&b| b == b'@') {
        let at = i + p;
        if h.get(at + 1..at + 4).is_some_and(|w| w.eq_ignore_ascii_case(b"PJL")) {
            return Some(at);
        }
        i = at + 1;
    }
    None
}

fn find(h: &[u8], n: &[u8], from: usize) -> Option<usize> {
    if n.is_empty() || from >= h.len() {
        return None;
    }
    h[from..].windows(n.len()).position(|w| w == n).map(|p| p + from)
}

// ------------------------------------------------------------ segments

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Lang {
    Ps,
    Pcl,
    Xl,
    Pdf,
    Other,
}

/// The language of one UEL-delimited segment: the PJL header says, or the
/// data does.
fn segment_lang(seg: &[u8]) -> (Lang, usize) {
    let mut i = 0;
    let mut declared: Option<String> = None;
    for _ in 0..500 {
        while seg.get(i).is_some_and(|b| is_ws(*b)) {
            i += 1;
        }
        if seg.get(i..i + 4).is_some_and(|w| w.eq_ignore_ascii_case(b"@PJL")) {
            let end = seg[i..].iter().position(|&c| c == b'\n' || c == b'\r').map(|e| i + e).unwrap_or(seg.len());
            let line = String::from_utf8_lossy(&seg[i + 4..end.min(i + 4 + 512)]).to_ascii_uppercase();
            if let Some(v) = line.trim().strip_prefix("ENTER")
                && let Some(v) = v.trim().strip_prefix("LANGUAGE")
            {
                declared = Some(v.trim().trim_start_matches('=').trim().to_string());
            }
            i = end;
        } else {
            break;
        }
    }
    let body = &seg[i..];
    if let Some(d) = declared {
        let l = if d.starts_with("POSTSCRIPT") || d == "PS" {
            Lang::Ps
        } else if d.starts_with("PCLXL") {
            Lang::Xl
        } else if d.starts_with("PDF") {
            Lang::Pdf
        } else if d.starts_with("PCL") && !d.starts_with("PCL3GUI") {
            Lang::Pcl
        } else {
            Lang::Other
        };
        return (l, i);
    }
    let t = trim_start(body);
    let l = if t.starts_with(b"%!") {
        Lang::Ps
    } else if t.starts_with(b") HP-PCL XL") {
        Lang::Xl
    } else if t.starts_with(b"%PDF") {
        Lang::Pdf
    } else if t.first() == Some(&0x1b) {
        Lang::Pcl
    } else {
        Lang::Other
    };
    (l, i)
}

fn trim_start(b: &[u8]) -> &[u8] {
    let n = b.iter().take_while(|c| is_ws(**c)).count();
    &b[n..]
}

fn scan_segment(seg: &[u8], base: usize, out: &mut Out) {
    let (lang, skip) = segment_lang(seg);
    let body = &seg[skip..];
    let b0 = base + skip;
    match lang {
        Lang::Ps => scan_ps(body, b0, out),
        Lang::Pcl => {
            scan_pcl(body, b0, out);
            hidden_ps(body, b0, out);
        }
        Lang::Other => hidden_ps(body, b0, out),
        // binary or structured languages that need a UEL or PJL to be left
        Lang::Xl | Lang::Pdf => {}
    }
}

/// A line `%!PS...` inside data that is declared as something else: printers
/// that detect the language by itself switch to PostScript there.
fn hidden_ps(body: &[u8], base: usize, out: &mut Out) {
    let mut i = 0;
    while let Some(p) = find(body, b"%!PS", i) {
        i = p + 4;
        if p == 0 || matches!(body[p - 1], b'\n' | b'\r') {
            out.add(base + p, "a PostScript program inside data of another language");
            scan_ps(&body[p..], base + p, out);
            return;
        }
    }
}

// ---------------------------------------------------------------- PCL 5

fn scan_pcl(b: &[u8], base: usize, out: &mut Out) {
    let n = b.len();
    let mut i = 0;
    while i < n {
        if b[i] != 0x1b {
            i += 1;
            continue;
        }
        let esc = i;
        i += 1;
        let Some(&p) = b.get(i) else { break };
        if !(0x21..=0x2f).contains(&p) {
            i += 1;
            continue;
        }
        let Some(&g) = b.get(i + 1) else { break };
        if !(0x60..=0x7e).contains(&g) {
            i += 1;
            continue;
        }
        let mut j = i + 2;
        loop {
            // value: [+-]digits[.digits]
            let vs = j;
            if matches!(b.get(j), Some(b'+' | b'-')) {
                j += 1;
            }
            while b.get(j).is_some_and(u8::is_ascii_digit) {
                j += 1;
            }
            if b.get(j) == Some(&b'.') {
                j += 1;
                while b.get(j).is_some_and(u8::is_ascii_digit) {
                    j += 1;
                }
            }
            let val: i64 = std::str::from_utf8(&b[vs..j])
                .ok()
                .and_then(|s| s.split('.').next().and_then(|t| t.trim_start_matches('+').parse().ok()))
                .unwrap_or(0);
            let Some(&term) = b.get(j) else {
                i = n;
                break;
            };
            j += 1;
            let up = term.to_ascii_uppercase();
            if let Some(w) = pcl_state_change(p, g, up, val) {
                out.add(base + esc, w);
            }
            let last = (0x40..=0x5e).contains(&term);
            // commands that carry binary data of `val` bytes
            if up == b'W' || (p == b'*' && g == b'b' && up == b'V') || (p == b'&' && g == b'p' && up == b'X') {
                j = j.saturating_add(val.clamp(0, i64::MAX / 4) as usize).min(n);
            }
            if last || !(0x60..=0x7e).contains(&term) {
                i = j;
                break;
            }
        }
        if out.full() {
            return;
        }
    }
}

fn pcl_state_change(p: u8, g: u8, term: u8, val: i64) -> Option<String> {
    match (p, g, term) {
        (b'*', b'c', b'F') if matches!(val, 0 | 2 | 3 | 5) => {
            Some(format!("PCL escape ESC*c{val}F deletes or makes permanent fonts"))
        }
        (b'&', b'f', b'X') if matches!(val, 6 | 8 | 10) => {
            Some(format!("PCL escape ESC&f{val}X deletes or makes permanent macros"))
        }
        (b'&', b'b', b'W') => Some("PCL escape ESC&b#W (printer configuration)".into()),
        _ => None,
    }
}

// ---------------------------------------------------------------- PostScript

#[derive(Clone, Debug, PartialEq)]
enum Tok<'a> {
    /// `/name`
    Lit(&'a [u8]),
    /// an executable name or number
    Word(&'a [u8]),
    /// `( ... )`, decoded when short
    Str(Vec<u8>),
    /// `<hex>`
    Hex,
    /// `{ } [ ] << >>`
    Open(u8),
    Close(u8),
}

fn is_delim(c: u8) -> bool {
    matches!(c, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%')
}

fn is_ps_ws(c: u8) -> bool {
    matches!(c, 0 | b'\t' | b'\n' | 0x0c | b'\r' | b' ' | 0x04)
}

struct PsScan<'a> {
    d: &'a [u8],
    base: usize,
    hist: Vec<Tok<'a>>,
    /// after `currentfile`: the filter name that must follow, then `filter`
    cf: u8,
    /// an ASCII85 / ASCIIHex filter on `currentfile` was named: blocks of
    /// encoded data may follow (at a line start) wherever the program reads
    pend_a85: bool,
    pend_hex: bool,
    /// a block cannot start before these offsets (it ran into a character
    /// that is not in the alphabet there): keeps the search linear
    fail_a85: usize,
    fail_hex: usize,
    skipped: Vec<(usize, usize)>,
    dict_watch: Option<(&'a [u8], u8)>,
}

fn scan_ps(d: &[u8], base: usize, out: &mut Out) {
    let mut s = PsScan {
        d,
        base,
        hist: Vec::new(),
        cf: 0,
        pend_a85: false,
        pend_hex: false,
        fail_a85: 0,
        fail_hex: 0,
        skipped: Vec::new(),
        dict_watch: None,
    };
    s.run(out);
    s.raw_pass(out);
}

impl<'a> PsScan<'a> {
    fn run(&mut self, out: &mut Out) {
        let d = self.d;
        let n = d.len();
        let mut i = 0;
        while i < n && !out.full() {
            let c = d[i];
            if is_ps_ws(c) {
                i += 1;
                continue;
            }
            // encoded data of a filter on currentfile starts a line of its own
            if (self.pend_a85 || self.pend_hex)
                && i > 0
                && matches!(d[i - 1], b'\n' | b'\r')
                && let Some(e) = self.try_block(i, out)
            {
                i = e;
                continue;
            }
            let start = i;
            match c {
                b'%' => {
                    while i < n && d[i] != b'\n' && d[i] != b'\r' {
                        i += 1;
                    }
                }
                b'(' => {
                    let (end, val, closed) = scan_string(d, i);
                    i = end;
                    if !closed {
                        out.add(
                            self.base + start,
                            "unterminated PostScript string (the scanner cannot follow the rest)",
                        );
                        return;
                    }
                    self.token(Tok::Str(val), start, out);
                }
                b'<' if d.get(i + 1) == Some(&b'<') => {
                    i += 2;
                    self.token(Tok::Open(b'D'), start, out);
                }
                b'<' if d.get(i + 1) == Some(&b'~') => match find(d, b"~>", i + 2) {
                    Some(e) => {
                        self.skipped.push((i, e + 2));
                        i = e + 2;
                        self.token(Tok::Hex, start, out);
                    }
                    None => {
                        out.add(self.base + start, "unterminated ASCII85 string");
                        return;
                    }
                },
                b'<' => match d[i + 1..].iter().position(|&x| x == b'>') {
                    Some(e) => {
                        i += e + 2;
                        self.token(Tok::Hex, start, out);
                    }
                    None => {
                        out.add(self.base + start, "unterminated hex string");
                        return;
                    }
                },
                b'>' => {
                    i += if d.get(i + 1) == Some(&b'>') { 2 } else { 1 };
                    self.token(Tok::Close(b'D'), start, out);
                }
                b'{' | b'[' => {
                    i += 1;
                    self.token(Tok::Open(c), start, out);
                }
                b'}' | b']' | b')' => {
                    i += 1;
                    self.token(Tok::Close(c), start, out);
                }
                b'/' => {
                    i += 1;
                    if d.get(i) == Some(&b'/') {
                        i += 1;
                    }
                    let s0 = i;
                    while i < n && !is_ps_ws(d[i]) && !is_delim(d[i]) {
                        i += 1;
                    }
                    self.token(Tok::Lit(&d[s0..i]), start, out);
                }
                _ => {
                    while i < n && !is_ps_ws(d[i]) && !is_delim(d[i]) {
                        i += 1;
                    }
                    let w = &d[start..i];
                    self.token(Tok::Word(w), start, out);
                }
            }
        }
    }

    /// A block of ASCII85 / ASCIIHex data at `from`: it runs to its
    /// terminator and holds only the characters of that encoding (an
    /// interpreter raises an error on anything else, so nothing in there is
    /// ever executed as code). The block is skipped by the tokeniser (random
    /// data would only confuse it) but looked through for what could be code
    /// that merely looks like encoded data.
    fn try_block(&mut self, from: usize, out: &mut Out) -> Option<usize> {
        for a85 in [true, false] {
            if (a85 && !self.pend_a85) || (!a85 && !self.pend_hex) {
                continue;
            }
            let fail = if a85 { self.fail_a85 } else { self.fail_hex };
            if from < fail {
                continue;
            }
            match scan_block(self.d, from, a85) {
                Ok(e) => {
                    self.skipped.push((from, e));
                    self.check_block(from, e, out);
                    return Some(e);
                }
                Err(at) => {
                    if a85 {
                        self.fail_a85 = at + 1;
                    } else {
                        self.fail_hex = at + 1;
                    }
                }
            }
        }
        None
    }

    /// What looks like data (long words only) is searched for the names of
    /// the operators that are refused anywhere, and for device names.
    fn check_block(&self, s: usize, e: usize, out: &mut Out) {
        let blk = &self.d[s..e];
        let mut i = 0;
        while i < blk.len() {
            if is_word(blk[i]) {
                let w0 = i;
                while i < blk.len() && is_word(blk[i]) {
                    i += 1;
                }
                let w = &blk[w0..i];
                if w.len() >= 8 && PS_HARD.iter().any(|h| h.as_bytes() == w) {
                    out.add(
                        self.base + s + w0,
                        format!("PostScript word {} hidden in an encoded data block", String::from_utf8_lossy(w)),
                    );
                }
            } else {
                if blk[i] == b'%'
                    && let Some(dev) = device_at(&blk[i..])
                {
                    out.add(
                        self.base + s + i,
                        format!("PostScript device name %{dev} hidden in an encoded data block"),
                    );
                }
                i += 1;
            }
        }
    }

    fn flag(&self, at: usize, out: &mut Out, what: String) {
        out.add(self.base + at, what);
    }

    fn token(&mut self, t: Tok<'a>, at: usize, out: &mut Out) {
        // currentfile may only feed an ASCII85/ASCIIHex filter
        match (&t, self.cf) {
            (Tok::Lit(n), 1) if *n == b"ASCII85Decode" || *n == b"A85" => {
                self.cf = 2;
                self.pend_a85 = true;
            }
            (Tok::Lit(n), 1) if *n == b"ASCIIHexDecode" || *n == b"AHx" => {
                self.cf = 2;
                self.pend_hex = true;
            }
            (_, 1) => {
                self.flag(
                    at,
                    out,
                    "currentfile is read directly (the scanner cannot follow where the data ends)".into(),
                );
                self.cf = 0;
            }
            (Tok::Word(w), 2) if *w == b"filter" => self.cf = 0,
            (_, 2) => {
                self.flag(at, out, "currentfile filter chain is not '/ASCII85Decode filter'".into());
                self.cf = 0;
            }
            _ => {}
        }
        match &t {
            Tok::Word(w) => {
                let name = String::from_utf8_lossy(w).into_owned();
                if *w == b"currentfile" {
                    self.cf = 1;
                } else if name == "token" || name == "run" || name == "quit" {
                    self.flag(
                        at,
                        out,
                        format!("PostScript operator {name} (parses or runs data, or stops the interpreter)"),
                    );
                } else if name == "exec" {
                    if !matches!(self.hist.last(), Some(Tok::Close(b'}'))) {
                        self.flag(at, out, "PostScript exec on something other than a procedure".into());
                    }
                } else if *w == b"file" {
                    self.check_file(at, out);
                } else if matches!(*w, b"put" | b"def" | b"store" | b"undef" | b"begin") {
                    self.check_dict_write(w, at, out);
                } else if *w == b"statusdict" || *w == b"systemdict" {
                    self.dict_watch = Some((w, 5));
                }
            }
            Tok::Lit(n) => {
                let name = String::from_utf8_lossy(n).into_owned();
                if PS_SOFT.contains(&name.as_str()) || name.to_ascii_lowercase().contains("password") {
                    self.flag(at, out, format!("PostScript name /{name}"));
                }
                if *n == b"statusdict" || *n == b"systemdict" {
                    self.dict_watch = Some((n, 5));
                }
            }
            Tok::Str(s) if is_device(s) => {
                self.flag(
                    at,
                    out,
                    format!("PostScript file device name ({})", String::from_utf8_lossy(&s[..s.len().min(24)])),
                );
            }
            _ => {}
        }
        if let Some((_, k)) = &mut self.dict_watch {
            *k = k.saturating_sub(1);
            if *k == 0 {
                self.dict_watch = None;
            }
        }
        self.hist.push(t);
        if self.hist.len() > 6 {
            self.hist.remove(0);
        }
    }

    fn check_file(&self, at: usize, out: &mut Out) {
        // `(path) (r) file` reads; any other mode, or a mode that is not a
        // literal, writes or hides what it does.
        let mode = match self.hist.last() {
            Some(Tok::Str(m)) => Some(m.clone()),
            _ => None,
        };
        let path = match self.hist.len().checked_sub(2).and_then(|k| self.hist.get(k)) {
            Some(Tok::Str(p)) => Some(p.clone()),
            _ => None,
        };
        let std = path.as_ref().is_some_and(|p| {
            let l = p.to_ascii_lowercase();
            l.starts_with(b"%stdout")
                || l.starts_with(b"%stderr")
                || l.starts_with(b"%stdin")
                || l.starts_with(b"%lineedit")
        });
        match mode {
            Some(m) if m == b"r" || std => {
                if m != b"r" && !std {
                    self.flag(at, out, "PostScript file in write mode".into());
                }
            }
            Some(_) => self.flag(at, out, "PostScript file opened for writing".into()),
            None => self.flag(at, out, "PostScript file with a mode that is not a literal string".into()),
        }
    }

    fn check_dict_write(&mut self, w: &[u8], at: usize, out: &mut Out) {
        if let Some((dict, _)) = self.dict_watch {
            let dict = String::from_utf8_lossy(dict).into_owned();
            let w = String::from_utf8_lossy(w).into_owned();
            let sys = dict != "statusdict";
            // `systemdict begin`/`serverdict begin` open the dictionary for
            // writing; a put/def into statusdict changes printer state
            if (sys && w == "begin") || (w == "put" || w == "def" || w == "store" || w == "undef") {
                self.flag(at, out, format!("PostScript write to {dict} ({w})"));
            }
        }
    }

    /// Whole words anywhere in the text the tokeniser walked or skipped over
    /// (strings and comments included), plus control bytes and device names.
    fn raw_pass(&self, out: &mut Out) {
        let d = self.d;
        let mut i = 0;
        let mut skipped = self.skipped.clone();
        skipped.sort_unstable();
        let mut sk = 0;
        let mut binary_seen = false;
        while i < d.len() && !out.full() {
            while sk < skipped.len() && skipped[sk].1 <= i {
                sk += 1;
            }
            if sk < skipped.len() && skipped[sk].0 <= i {
                i = skipped[sk].1;
                continue;
            }
            let c = d[i];
            if is_word(c) {
                let s = i;
                while i < d.len() && is_word(d[i]) {
                    i += 1;
                }
                // `setsystemparams` and friends inside a string or comment
                let w = &d[s..i];
                if w.len() >= 3 && w.len() <= 20 && PS_HARD.iter().any(|h| h.as_bytes() == w) {
                    out.add(
                        self.base + s,
                        format!("PostScript word {} (found in text or binary data)", String::from_utf8_lossy(w)),
                    );
                }
                continue;
            }
            if c == b'%'
                && let Some(dev) = device_at(&d[i..])
            {
                out.add(self.base + i, format!("PostScript device name %{dev}"));
            }
            if !binary_seen && c < 0x20 && !is_ps_ws(c) {
                binary_seen = true;
                out.add(self.base + i, "binary data inside PostScript (the scanner cannot follow where it ends)");
            }
            i += 1;
        }
    }
}

/// `Ok(end)` when the bytes from `from` are encoded data up to and including
/// the terminator; `Err(at)` with the offset where they stopped looking like
/// data. Encoders write long lines: a short word that is followed by more
/// words (`0 startjob`, `q 0 0 100 100 re f Q`) is code that happens to use
/// the characters of the alphabet, not data.
fn scan_block(d: &[u8], from: usize, a85: bool) -> std::result::Result<usize, usize> {
    let mut j = from;
    let mut cur = 0usize; // length of the word being read
    let mut short_at: Option<usize> = None; // a finished word shorter than 8
    while j < d.len() {
        let c = d[j];
        if is_ps_ws(c) {
            if cur > 0 && cur < 8 {
                short_at = Some(j);
            }
            cur = 0;
            j += 1;
            continue;
        }
        let end = if a85 { c == b'~' } else { c == b'>' };
        if end {
            if a85 {
                return if d.get(j + 1) == Some(&b'>') { Ok(j + 2) } else { Err(j) };
            }
            return Ok(j + 1);
        }
        let ok = if a85 { matches!(c, b'!'..=b'u' | b'z') } else { c.is_ascii_hexdigit() };
        if !ok {
            return Err(j);
        }
        if cur == 0
            && let Some(p) = short_at
        {
            return Err(p);
        }
        cur += 1;
        j += 1;
    }
    Err(d.len())
}

/// Decode a `( ... )` string; the end, the (short) value and whether it closed.
fn scan_string(d: &[u8], start: usize) -> (usize, Vec<u8>, bool) {
    let mut depth = 0usize;
    let mut i = start;
    let mut val = Vec::new();
    while i < d.len() {
        let c = d[i];
        match c {
            b'\\' => {
                i += 1;
                if let Some(&e) = d.get(i) {
                    let r = match e {
                        b'n' => b'\n',
                        b'r' => b'\r',
                        b't' => b'\t',
                        b'b' => 8,
                        b'f' => 12,
                        b'0'..=b'7' => {
                            let mut v = 0u32;
                            let mut k = 0;
                            while k < 3 && d.get(i).is_some_and(|x| (b'0'..=b'7').contains(x)) {
                                v = v * 8 + (d[i] - b'0') as u32;
                                i += 1;
                                k += 1;
                            }
                            i -= 1;
                            v as u8
                        }
                        b'\n' | b'\r' => {
                            i += 1;
                            continue;
                        }
                        other => other,
                    };
                    if val.len() < 64 {
                        val.push(r);
                    }
                }
            }
            b'(' => {
                depth += 1;
                if depth > 1 && val.len() < 64 {
                    val.push(c);
                }
            }
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return (i + 1, val, true);
                }
                if val.len() < 64 {
                    val.push(c);
                }
            }
            _ => {
                if val.len() < 64 {
                    val.push(c);
                }
            }
        }
        i += 1;
    }
    (d.len(), val, false)
}

/// `(%Disk0%file)`: a string naming a device of the printer's storage.
fn is_device(s: &[u8]) -> bool {
    s.first() == Some(&b'%') && device_at(s).is_some()
}

fn device_at(s: &[u8]) -> Option<String> {
    // `%name%` or `%nameDIGITS%`, with name one of the storage devices
    let rest = s.strip_prefix(b"%")?;
    let end = rest.iter().position(|&c| !(c.is_ascii_alphanumeric()))?;
    if rest[end] != b'%' && rest[end] != b')' && rest[end] != 0 {
        return None;
    }
    let name = String::from_utf8_lossy(&rest[..end]).to_ascii_lowercase();
    let base = name.trim_end_matches(|c: char| c.is_ascii_digit());
    PS_DEVICES.contains(&base).then(|| rest[..end].iter().map(|&c| c as char).collect::<String>())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bad(d: &[u8]) -> bool {
        !scan(d).is_empty()
    }

    #[test]
    fn clean_jobs_pass() {
        let ok = b"\x1b%-12345X@PJL JOB NAME=\"x\"\r\n@PJL SET COPIES=2\r\n@PJL ENTER LANGUAGE=POSTSCRIPT\r\n%!PS-Adobe-3.0\n/Helvetica findfont 12 scalefont setfont 72 700 moveto (hi) show showpage\n\x1b%-12345X@PJL EOJ\r\n";
        assert!(scan(ok).is_empty(), "{:?}", scan(ok));
        assert!(scan(b"\x1bE\x1b&l26A plain pcl").is_empty());
    }

    #[test]
    fn dangerous_pjl_is_found() {
        for b in [
            &b"@PJL FSDOWNLOAD FORMAT:BINARY SIZE=1 NAME=\"0:/x\"\r\n"[..],
            b"@PJL DEFAULT PASSWORD=0\r\n",
            b"@PJL INITIALIZE\r\n",
            b"@PJL SET SERVICEMODE=HPBOOT\r\n",
            b"@PJL DMCMD ASCIIHEX=\"00\"\r\n",
            b"@PJL OPMSG DISPLAY=\"x\"\r\n",
            b"@PJL RESET\r\n",
            b"@pjl fsdelete name=\"0:/x\"\r\n",
            b"@PJL SET PASSWORD=1234\r\n",
            b"@PJL SET LPARM:POSTSCRIPT FOO=1\r\n",
            b"@PJL FSQUERY NAME=\"0:\"\r\n",
            b"@PJL JOB FOO=1\r\n",
        ] {
            assert!(bad(b), "{:?}", String::from_utf8_lossy(b));
        }
    }

    #[test]
    fn driver_pjl_is_allowed() {
        let h = b"\x1b%-12345X@PJL\r\n@PJL JOB NAME=\"Report\"\r\n@PJL COMMENT hello world\r\n@PJL SET ECONOMODE=ON\r\n@PJL SET RESOLUTION=600\r\n@PJL SET DUPLEX=ON\r\n@PJL SET COPIES=3\r\n@PJL SET PAPER=A4\r\n@PJL SET RET=MEDIUM\r\n@PJL SET JOBATTR=\"@JOB=x\"\r\n@PJL SET LPARM:PCL SYMSET=ROMAN8\r\n@PJL ENTER LANGUAGE=PCL\r\n\x1bE\x1b&l26A\x1bE\x1b%-12345X@PJL EOJ NAME=\"Report\"\r\n\x1b%-12345X";
        assert!(scan(h).is_empty(), "{:?}", scan(h));
    }

    #[test]
    fn dangerous_postscript_is_found() {
        for b in [
            &b"%!PS\n<< /Password 0 >> setsystemparams\n"[..],
            b"%!PS\n0 startjob pop\n",
            b"%!PS\n(%disk0%x) (w) file closefile\n",
            b"%!PS\n(x) deletefile\n",
            b"%!PS\nserverdict begin 0 exitserver\n",
        ] {
            assert!(bad(b), "{:?}", String::from_utf8_lossy(b));
        }
        // words that only contain an operator name are fine
        assert!(scan(b"%!PS\n/mystartjobber 1 def\n").is_empty());
        // data that is not PostScript is not read as PostScript
        assert!(scan(b"binary startjob data").is_empty());
    }

    // The bypasses of review 1 (H1).

    #[test]
    fn bypass_cvn_cvx_exec_from_hex() {
        assert!(bad(b"%!PS\n<7365747379737465 6d706172616d73> cvn cvx exec\n"));
    }

    #[test]
    fn bypass_filter_cvx_exec() {
        assert!(bad(b"%!PS\ncurrentfile /ASCIIHexDecode filter cvx exec\n7365747379737465 6d706172616d73>\n"));
        assert!(bad(b"%!PS\ncurrentfile /ASCII85Decode filter cvx exec\n+:1X?~>\n"));
    }

    #[test]
    fn bypass_token_run_exec() {
        assert!(bad(b"%!PS\n(1 2 add) token pop exec\n"));
        assert!(bad(b"%!PS\n(%os%script) run\n"));
        assert!(bad(b"%!PS\n(\\163etsystemparams) token pop exec\n"));
        assert!(bad(b"%!PS\ncurrentfile token pop exec\n"));
    }

    #[test]
    fn bypass_after_pcl_over_4k() {
        let mut d = b"\x1bE".to_vec();
        d.extend(std::iter::repeat_n(b'.', 6000));
        d.extend_from_slice(b"\x1b%-12345X@PJL ENTER LANGUAGE=POSTSCRIPT\r\n%!PS\n<< /Password 0 >> setsystemparams\n");
        assert!(bad(&d));
        // no PJL at all: a PostScript line inside PCL data
        let mut d = b"\x1bE".to_vec();
        d.extend(std::iter::repeat_n(b'.', 6000));
        d.extend_from_slice(b"\n%!PS\n0 startjob\n");
        assert!(bad(&d));
        // declared PostScript but no %!PS marker
        let mut d = b"\x1b%-12345X@PJL ENTER LANGUAGE=POSTSCRIPT\r\n".to_vec();
        d.extend(std::iter::repeat_n(b' ', 9000));
        d.extend_from_slice(b"0 startjob\n");
        assert!(bad(&d));
    }

    #[test]
    fn bypass_pdf_with_uel_and_pjl() {
        let mut d = b"%PDF-1.4\n1 0 obj<<>>endobj\n".to_vec();
        d.extend(std::iter::repeat_n(b'x', 5000));
        d.extend_from_slice(b"\n\x1b%-12345X@PJL FSDOWNLOAD NAME=\"0:/a\" SIZE=1\r\n");
        assert!(bad(&d));
        let mut d = b"%PDF-1.4\n".to_vec();
        d.extend_from_slice(b"\n@PJL DEFAULT PASSWORD=0\n%%EOF\n");
        assert!(bad(&d));
        // a plain PDF is fine
        assert!(!bad(b"%PDF-1.4\n1 0 obj<</A(@PJL in a string)>>endobj\n%%EOF\n"));
    }

    #[test]
    fn bypass_missing_operators() {
        for b in [
            &b"%!PS\n(x) setpassword\n"[..],
            b"%!PS\n(n) setprintername\n",
            b"%!PS\nstatusdict /foo 1 put\n",
            b"%!PS\nserverdict /x 1 put\n",
            b"%!PS\nsystemdict begin /x 1 def end\n",
            b"%!PS\n(%Disk0%a) (w) file closefile\n",
            b"%!PS\n(%hdd%a) (r) file closefile\n",
            b"%!PS\n(%Flash%) { pop } 256 string filenameforall\n",
            b"%!PS\n(%os%x) (r) file pop\n",
            b"%!PS\n(a)  (a+) file pop\n",
            b"%!PS\n(a) (w)  file pop\n",
            b"%!PS\n(%rom%x) (r) file closefile\n",
            b"%!PS\nquit\n",
            b"%!PS\n(x) (y) renamefile\n",
            b"%!PS\n<< /SystemParamsPassword (x) >> setsystemparams\n",
            b"%!PS\nsystemdict /setsystemparams get exec\n",
            b"%!PS\n/f currentfile eexec\n",
        ] {
            assert!(bad(b), "{:?}", String::from_utf8_lossy(b));
        }
    }

    #[test]
    fn bypass_pcl_state_changes() {
        for b in [
            &b"\x1bE\x1b*c0F"[..],
            b"\x1bE\x1b&f6X",
            b"\x1bE\x1b&b16W0123456789abcdef",
            b"\x1bE\x1b&f10X",
            b"\x1bE\x1b*c5F",
        ] {
            assert!(bad(b), "{:?}", b);
        }
        // benign: a font download carries bytes that look like escapes
        assert!(!bad(b"\x1bE\x1b(s10W\x1b*c0F\x1b*c0F\x1b&l1X\x1b*b5W\x1b&f6X"));
    }

    #[test]
    fn desync_attempts() {
        // a binary data read on the job stream hides what follows
        assert!(bad(b"%!PS\n/s 1 string def currentfile s readstring pop\n(\nstartjob\n"));
        // an image whose data source is the bare job stream
        assert!(bad(b"%!PS\n1 1 8 [1 0 0 1 0 0] currentfile image\n(\n0 startjob\n"));
        // code behind an ASCII85 marker that is not ASCII85
        assert!(bad(b"%!PS\ncurrentfile /ASCII85Decode filter pop 1 1 8 [1 0 0 1 0 0] {<00>} image\n0 startjob\n~>\n"));
        // control bytes in a string (binary data)
        assert!(bad(b"%!PS\n(\x00\x01\x02) pop\n"));
        // an unterminated string swallows the rest
        assert!(bad(b"%!PS\n(abc\n0 startjob\n"));
    }

    #[test]
    fn candidate_data_blocks_do_not_make_the_scan_quadratic() {
        // an ASCII85 filter is named; then a million lines that all look like
        // data but never end with ~>
        let mut d = b"%!PS\ncurrentfile /ASCII85Decode filter pop\n".to_vec();
        for _ in 0..1_000_000 {
            d.extend_from_slice(b"abcdefghijkl\n");
        }
        let t = std::time::Instant::now();
        let _ = scan(&d);
        assert!(t.elapsed().as_secs() < 5, "{:?}", t.elapsed());
        // short words amid the data candidates, many times
        let mut d = b"%!PS\ncurrentfile /ASCII85Decode filter pop\n".to_vec();
        for _ in 0..300_000 {
            d.extend_from_slice(b"abcdefghijkl\nq\n");
        }
        d.extend_from_slice(b"~>\n");
        let t = std::time::Instant::now();
        let _ = scan(&d);
        assert!(t.elapsed().as_secs() < 5, "{:?}", t.elapsed());
    }

    #[test]
    fn bounded_on_huge_junk() {
        let junk = b"@PJL ".repeat(200_000);
        let t = std::time::Instant::now();
        let f = scan(&junk);
        assert!(f.len() <= 51 && t.elapsed().as_secs() < 5);
        let junk = b"\x1b%-12345X".repeat(200_000);
        let t = std::time::Instant::now();
        let _ = scan(&junk);
        assert!(t.elapsed().as_secs() < 10);
    }

    #[test]
    fn a85_image_is_skipped_not_scanned() {
        // dense ASCII85 text with `(`, `%`, `/` must not desync the tokeniser
        let mut d = b"%!PS-Adobe-3.0\ngsave\n<< /ImageType 1 /Width 8 /Height 8 /BitsPerComponent 8 /Decode [0 1] /ImageMatrix [8 0 0 -8 0 8] /DataSource currentfile /ASCII85Decode filter /RunLengthDecode filter >> image\n".to_vec();
        d.extend_from_slice(b"s8W-!(%/<>[]\n87cURD]i,\"Ebo80~>\ngrestore\nshowpage\n");
        assert!(scan(&d).is_empty(), "{:?}", scan(&d));
    }
}
