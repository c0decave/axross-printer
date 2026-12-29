//! The passthrough scanner (docs/SCANNER.md): a ready-made `.ps`, `.pcl`,
//! `.prn` or PDF file that the user chooses to send as it is gets looked
//! through first.
//!
//! This is a HEURISTIC GUARD, not a sandbox. PostScript is Turing-complete,
//! so no scanner can prove a program harmless, and a blocklist of operators
//! can never be complete (a program can reach any operator through
//! `systemdict`, patch a procedure at run time, or compute a name). The
//! scanner is therefore honest about what it does. Every finding has a CLASS:
//!
//! * [`Class::Hard`]: a NAMED dangerous device operation (PJL outside the
//!   allow-list, `setsystemparams`, `startjob`, file operations on the
//!   printer's disk, PCL permanent-state escapes). Refused unless the user
//!   passes `--allow-printer-control`. It stays refused when `--allow-dynamic-ps`
//!   is given.
//! * [`Class::Dynamic`]: the file contains PostScript that can run code the
//!   scanner cannot see (computed operators, `cvx exec`, dictionary walks,
//!   patched procedures, `stopped` on a computed object, binary tokens, an
//!   unknown page language). It is not a verdict that the file is hostile
//!   (many drivers do it); the user is told the printer will run arbitrary
//!   PostScript and must agree for this one job (`--allow-dynamic-ps`, or the
//!   GUI's confirmation dialog).
//!
//! A DSC-conforming document (`%!PS-Adobe-`) may use a short allow-list of
//! well-known driver idioms (`{version cvx exec} stopped`, `quit` inside an
//! error procedure, an `eexec` Type 1 font inside a font resource, ...).
//! Everything else that hides code is "dynamic".
//!
//! The WHOLE file is walked; every `UEL` (`ESC%-12345X`) starts a new
//! segment. The language of a segment is the FIRST `@PJL ENTER LANGUAGE=` of
//! its header (a printer takes the first one), or else the one the data looks
//! like. PostScript clones (KPDL3, BR-SCRIPT3, ...) are scanned as PostScript;
//! a language the scanner does not know gets the strictest scan.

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
    // sent by common HP, Xerox and Ricoh drivers (job scope)
    "USERNAME",
    "STRINGCODESET",
    "HOLD",
    "HOLDKEY",
    "COLORMODE",
    "SORT",
    "STAPLE",
    "PUNCH",
];

/// `@PJL SET LPARM:<language> <name>=` names a job may set.
const LPARM_ALLOWED: &[&str] =
    &["SYMSET", "FONTSOURCE", "FONTNUMBER", "PITCH", "PTSIZE", "FORMLINES", "LINETERMINATION", "PRTPSERRS"];

/// PJL commands that only frame a job or ask a question.
const PJL_ALLOWED: &[&str] = &["JOB", "EOJ", "ENTER", "COMMENT", "INFO", "INQUIRE", "ECHO", "USTATUS", "USTATUSOFF"];

/// PostScript names that are refused wherever they stand (as an operator, as a
/// literal name, or as a bare word in any text the tokeniser cannot follow):
/// the device operations that need a NAME to be reached in plain text.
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
    "serverdict",
];

/// Names (as `/name` or as an executable word) that fetch or run code the
/// scanner cannot see.
const PS_DYNAMIC_NAMES: &[&str] = &[
    "token",
    "run",
    "exec",
    "quit",
    "cvx",
    "cvn",
    "runlibfile",
    "dictstack",
    "execuserobject",
    "internaldict",
    "stopped",
];

/// Keys of `statusdict` that ordinary Level 1 drivers set.
const STATUSDICT_KEYS: &[&str] = &[
    "manualfeed",
    "manualfeedtimeout",
    "jobtimeout",
    "waittimeout",
    "jobname",
    "lettertray",
    "legaltray",
    "a4tray",
    "a3tray",
    "b5tray",
    "11x17tray",
];

/// Words after `}` that are not the name under which a procedure is stored.
const PS_CONTROL: &[&str] = &["exec", "if", "ifelse", "stopped", "forall", "repeat", "loop", "for", "cshow", "kshow"];

/// Dictionaries from which any operator can be fetched.
fn is_dict_source(n: &[u8]) -> bool {
    matches!(n, b"systemdict" | b"statusdict" | b"serverdict" | b"currentdict")
}

/// Devices of a printer's storage: a string `(%Disk0%...)` names one.
const PS_DEVICES: &[&str] = &["disk", "flash", "rom", "hdd", "hd", "os", "nvram", "ram", "card", "usb", "sd", "boot"];

/// How serious a finding is (see the module documentation).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// A named dangerous operation: refused unless `--allow-printer-control`.
    Hard,
    /// Code the scanner cannot follow: needs the user's per-job agreement.
    Dynamic,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub offset: usize,
    pub what: String,
    pub class: Class,
}

const UEL: &[u8] = b"\x1b%-12345X";
const MAX_FINDINGS: usize = 50;

struct Out {
    v: Vec<Finding>,
    /// how many more bytes of `eexec` data may be decrypted, all sections of the job together
    eexec_budget: usize,
}

impl Out {
    fn add(&mut self, offset: usize, what: impl Into<String>) {
        self.push(offset, what.into(), Class::Hard);
    }
    fn dynamic(&mut self, offset: usize, what: impl Into<String>) {
        self.push(offset, what.into(), Class::Dynamic);
    }
    fn push(&mut self, offset: usize, what: String, class: Class) {
        if self.v.len() <= MAX_FINDINGS {
            self.v.push(Finding { offset, what, class });
        }
    }
    fn full(&self) -> bool {
        self.v.len() > MAX_FINDINGS
    }
}

/// Look through a whole job. Empty result: nothing suspicious was found (that
/// is NOT a promise that the job is harmless).
pub fn scan(data: &[u8]) -> Vec<Finding> {
    let mut out = Out { v: Vec::new(), eexec_budget: EEXEC_BUDGET };
    scan_into(data, &mut out);
    out.v
}

fn scan_into(data: &[u8], out: &mut Out) {
    scan_pjl(data, out);
    // segments between UELs; each has its own language
    let mut starts = vec![(0usize, 0usize)];
    let mut i = 0;
    while let Some(p) = find(data, UEL, i) {
        starts.push((p + UEL.len(), p));
        i = p + UEL.len();
        if starts.len() > 100_000 {
            out.add(p, t!("scan.uel_many"));
            break;
        }
    }
    for (k, &(s, _)) in starts.iter().enumerate() {
        let e = starts.get(k + 1).map(|x| x.1).unwrap_or(data.len());
        if s < e {
            scan_segment(&data[s..e], s, out);
        }
        if out.full() {
            break;
        }
    }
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
    // any control byte (line break, form feed, NUL, ESC...) may end a line
    j == 0 || data[j - 1] < 0x20 || data[..j].ends_with(UEL)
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
        return Some(t!("scan.pjl_odd", word = verb.chars().take(20).collect::<String>()));
    }
    if !PJL_ALLOWED.contains(&verb.as_str()) && verb != "SET" {
        return Some(t!("scan.pjl_not_allowed", verb = verb.as_str()));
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
                    return Some(t!("scan.pjl_lparm", lang = lang_param, name = name.as_str()));
                }
            } else if !SET_ALLOWED.contains(&var.as_str()) {
                return Some(t!("scan.pjl_set", var = var.as_str()));
            }
        }
        "ENTER" => {
            if !rest.to_ascii_uppercase().starts_with("LANGUAGE") {
                return Some(t!("scan.pjl_enter"));
            }
        }
        "JOB" => {
            // JOB NAME=..., START=..., END=...
            let up = rest.to_ascii_uppercase();
            let ok = up.is_empty() || ["NAME", "START", "END", "DISPLAY"].iter().any(|k| up.starts_with(k));
            if !ok {
                return Some(t!("scan.pjl_job"));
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
    /// Data that looks like nothing in particular (or a known raster
    /// language such as PCL3GUI): only a hidden PostScript line matters.
    Other,
    /// A language the scanner does not know: the strictest scan.
    Unknown,
}

/// A language name of `@PJL ENTER LANGUAGE=`.
fn classify_language(name: &str) -> Lang {
    let d = name.trim().trim_matches('"').to_ascii_uppercase();
    let d = d.as_str();
    if d.starts_with("POSTSCRIPT")
        || d.starts_with("PS")
        || d.contains("SCRIPT")
        || d.starts_with("KPDL")
        || d.starts_with("ADOBE")
    {
        Lang::Ps
    } else if d.starts_with("PCLXL") {
        Lang::Xl
    } else if d.starts_with("PDF") {
        Lang::Pdf
    } else if d.starts_with("PCL3GUI")
        || d.starts_with("HPGL")
        || d.starts_with("PWG")
        || d.starts_with("URF")
        || d.starts_with("ZJ")
    {
        Lang::Other
    } else if d.starts_with("PCL") {
        Lang::Pcl
    } else {
        Lang::Unknown
    }
}

struct SegInfo {
    lang: Lang,
    /// Offset of the data after the PJL header.
    skip: usize,
    /// A LATER `ENTER LANGUAGE` that names PostScript, an unknown language or
    /// PDF (a printer takes the first, a confused one may take another).
    extra: Vec<Lang>,
}

/// The language of one UEL-delimited segment: the PJL header says (the FIRST
/// `ENTER LANGUAGE` wins, as on a printer), or the data does.
fn segment_lang(seg: &[u8]) -> SegInfo {
    let mut i = 0;
    let mut declared: Vec<Lang> = Vec::new();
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
                declared.push(classify_language(v.trim().trim_start_matches('=')));
            }
            i = end;
        } else {
            break;
        }
    }
    if let Some(&first) = declared.first() {
        let extra = declared.iter().copied().filter(|l| *l != first && !matches!(l, Lang::Pcl | Lang::Xl)).collect();
        return SegInfo { lang: first, skip: i, extra };
    }
    let t = trim_start(&seg[i..]);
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
    SegInfo { lang: l, skip: i, extra: Vec::new() }
}

fn trim_start(b: &[u8]) -> &[u8] {
    let n = b.iter().take_while(|c| is_ws(**c)).count();
    &b[n..]
}

fn scan_segment(seg: &[u8], base: usize, out: &mut Out) {
    let info = segment_lang(seg);
    let body = &seg[info.skip..];
    let b0 = base + info.skip;
    let mut langs = vec![info.lang];
    langs.extend(info.extra);
    for lang in langs {
        match lang {
            Lang::Ps => scan_ps(body, b0, false, out),
            Lang::Pcl => {
                scan_pcl(body, b0, out);
                hidden_ps(body, b0, false, out);
            }
            Lang::Other => hidden_ps(body, b0, false, out),
            Lang::Pdf => scan_pdf(body, b0, out),
            Lang::Unknown => {
                out.dynamic(b0, t!("scan.lang_unknown"));
                scan_ps(body, b0, true, out);
                scan_pcl(body, b0, out);
            }
            // binary or structured languages that need a UEL or PJL to be left
            Lang::Xl => {}
        }
        if out.full() {
            return;
        }
    }
}

/// A line `%!` that starts a PostScript program (`%!PS`, `%!Adobe`, or a
/// bare `%!` line), but not a font file header.
fn ps_marker_at(body: &[u8], p: usize) -> bool {
    if !(p == 0 || matches!(body[p - 1], b'\n' | b'\r')) {
        return false;
    }
    let rest = &body[p + 2..];
    if rest.starts_with(b"PS-AdobeFont") || rest.starts_with(b"FontType") {
        return false;
    }
    rest.first().is_none_or(|c| matches!(c, b'\n' | b'\r')) || rest.starts_with(b"PS") || rest.starts_with(b"Adobe")
}

/// A PostScript line inside data declared as something else: printers that
/// detect the language by themselves switch to PostScript there.
fn hidden_ps(body: &[u8], base: usize, strict: bool, out: &mut Out) {
    let mut i = 0;
    while let Some(p) = find(body, b"%!", i) {
        i = p + 2;
        if ps_marker_at(body, p) {
            out.dynamic(base + p, t!("scan.ps_in_other"));
            scan_ps(&body[p..], base + p, strict, out);
            return;
        }
    }
}

/// PDF: only the passthrough of PostScript matters (an XObject of subtype PS,
/// or a program in the clear). Compressed streams are not looked into.
fn scan_pdf(body: &[u8], base: usize, out: &mut Out) {
    // names may be written with #xx escapes (`/Subtype /#50S` is `/Subtype /PS`, and the key
    // itself can be escaped): every name is decoded before it is compared
    let mut i = 0;
    while let Some(p) = body[i..].iter().position(|b| *b == b'/').map(|x| x + i) {
        let (key, after) = pdf_name(body, p + 1);
        i = after.max(p + 1);
        if key != b"Subtype" {
            continue;
        }
        let mut j = after;
        while body.get(j).is_some_and(|b| is_ws(*b)) {
            j += 1;
        }
        if body.get(j) == Some(&b'/') && pdf_name(body, j + 1).0 == b"PS" {
            out.dynamic(base + p, t!("scan.pdf_ps_xobject"));
            break;
        }
    }
    let mut i = 0;
    while let Some(p) = find(body, b"%!", i) {
        i = p + 2;
        if ps_marker_at(body, p) {
            out.dynamic(base + p, t!("scan.ps_in_pdf"));
            let end = find(body, b"endstream", p).unwrap_or(body.len());
            scan_ps(&body[p..end], base + p, true, out);
            return;
        }
    }
}

/// The name that starts at `from` (after the slash), `#xx` escapes decoded, and where it ends.
fn pdf_name(b: &[u8], from: usize) -> (Vec<u8>, usize) {
    let mut out = Vec::new();
    let mut i = from;
    while i < b.len() && !is_ws(b[i]) && !is_delim(b[i]) {
        if b[i] == b'#'
            && let Some(h) = b.get(i + 1..i + 3)
            && h.iter().all(u8::is_ascii_hexdigit)
        {
            out.push(u8::from_str_radix(std::str::from_utf8(h).unwrap_or("0"), 16).unwrap_or(0));
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    (out, i)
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
        (b'*', b'c', b'F') if matches!(val, 0 | 2 | 3 | 5) => Some(t!("scan.pcl_fonts", val = val)),
        (b'&', b'f', b'X') if matches!(val, 6 | 8 | 10) => Some(t!("scan.pcl_macros", val = val)),
        (b'&', b'b', b'W') => Some(t!("scan.pcl_config")),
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

/// What the tokeniser remembers about the `{` of a procedure that is being
/// read: whether a dictionary stood before it (`systemdict { ... } forall`)
/// and the name it will be stored under (`/p { ... } def`).
type ProcInfo = (bool, Option<Vec<u8>>);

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
    /// a DSC-conforming document, scanned with the idiom allow-list on
    idioms: bool,
    /// token counter, and the token number of the last dictionary source
    ctr: usize,
    last_dict_src: Option<usize>,
    depth: usize,
    stack: Vec<ProcInfo>,
    overflow: usize,
    /// of the procedure the last `}` closed
    closed_dict: bool,
    pending_name: Option<Vec<u8>>,
    /// names that were defined as procedures (`/p { ... } def`)
    proc_names: std::collections::HashSet<Vec<u8>>,
    get_ok: bool,
    cvx_ok: bool,
    in_font: bool,
    eexec_pending: bool,
    eexec_count: usize,
    bin_tok: bool,
}

/// The most `eexec` data one scan of a job decrypts, all sections together. Only what the decoder
/// really reads is counted: a hex section ends at its first other byte, a binary one runs to the
/// end of its data (twice the read cap of the whole job), so only a file stuffed with many
/// sections can reach it; what is beyond is reported, never passed.
const EEXEC_BUDGET: usize = 1 << 30;

/// How much cipher text is decrypted and checked at a time.
const EEXEC_CHUNK: usize = 1 << 20;

fn scan_ps(d: &[u8], base: usize, strict: bool, out: &mut Out) {
    let dsc = !strict && trim_start(d).starts_with(b"%!PS-Adobe-");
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
        idioms: dsc,
        ctr: 0,
        last_dict_src: None,
        depth: 0,
        stack: Vec::new(),
        overflow: 0,
        closed_dict: false,
        pending_name: None,
        proc_names: Default::default(),
        get_ok: false,
        cvx_ok: false,
        in_font: false,
        eexec_pending: false,
        eexec_count: 0,
        bin_tok: false,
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
                    self.comment(&d[start..i]);
                }
                b'(' => {
                    let (end, val, closed) = scan_string(d, i);
                    i = end;
                    if !closed {
                        out.dynamic(self.base + start, t!("scan.ps_string_open"));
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
                        out.dynamic(self.base + start, t!("scan.a85_open"));
                        return;
                    }
                },
                b'<' => match d[i + 1..].iter().position(|&x| x == b'>') {
                    Some(e) => {
                        i += e + 2;
                        self.token(Tok::Hex, start, out);
                    }
                    None => {
                        out.dynamic(self.base + start, t!("scan.hex_open"));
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
                    self.binary_token(&d[s0..i], start, out);
                    self.token(Tok::Lit(&d[s0..i]), start, out);
                }
                _ => {
                    while i < n && !is_ps_ws(d[i]) && !is_delim(d[i]) {
                        i += 1;
                    }
                    let w = &d[start..i];
                    self.binary_token(w, start, out);
                    self.token(Tok::Word(w), start, out);
                    if self.eexec_pending {
                        self.eexec_pending = false;
                        i = self.skip_eexec(i, out);
                    }
                }
            }
        }
    }

    /// Bytes 0x80 to 0x9f start a PostScript Level 2 binary token: a name such
    /// as `setsystemparams` can be written as two bytes, with no letters.
    fn binary_token(&mut self, w: &[u8], at: usize, out: &mut Out) {
        if !self.bin_tok && w.iter().any(|b| (0x80..=0x9f).contains(b)) {
            self.bin_tok = true;
            out.dynamic(self.base + at, t!("scan.ps_bin_token"));
        }
    }

    /// DSC comments that say a Type 1 font follows.
    fn comment(&mut self, line: &[u8]) {
        if line.starts_with(b"%%BeginResource: font") || line.starts_with(b"%%BeginFont") {
            self.in_font = true;
        } else if line.starts_with(b"%%EndResource") || line.starts_with(b"%%EndFont") {
            self.in_font = false;
        }
    }

    /// The encrypted part of a Type 1 font (`currentfile eexec` in a font
    /// resource): it is decrypted (a fixed, public cipher) and the plain text
    /// is searched for the named device operations and a few code-making
    /// words. Everything else a font program can do stays unchecked (see
    /// docs/SCANNER.md).
    fn skip_eexec(&mut self, from: usize, out: &mut Out) -> usize {
        self.eexec_count += 1;
        if self.eexec_count > 64 {
            out.dynamic(self.base + from, t!("scan.fonts_many"));
            return from;
        }
        let d = self.d;
        let mut s = from;
        while s < d.len() && is_ps_ws(d[s]) {
            s += 1;
        }
        // A printer decrypts everything after `eexec` and runs it until the font's own
        // `currentfile closefile`; nothing else ends it: not a run of zeros (the 512 zeros
        // and `cleartomark` after the font are plain text AFTER that), not a resource
        // marker. So the whole rest of the data is decrypted, however long it is, in chunks
        // (the memory stays bounded), and without a `closefile` it runs to the end of the file.
        // The tokeniser carries on after the first `closefile`; but a `closefile` that is not
        // the real end (in a string, a comment, a name) must not hide what follows, so the
        // plain text is checked to the very end, and the rest is read as clear text as well.
        let mut rest = &d[s..];
        let hex = rest.len() >= 4 && rest[..4].iter().all(u8::is_ascii_hexdigit);
        let mut dec = EexecDecoder::new(hex);
        let mut buf: Vec<u8> = Vec::new();
        let mut drained = 0usize; // plain bytes that left `buf` (the lead-in is not counted)
        let mut from = 0usize; // where the checking goes on in `buf`
        let mut sfrom = 0usize; // where the search for `closefile` goes on in `buf`
        let mut close: Option<usize> = None; // plain offset just after the first `closefile`
        loop {
            let take = rest.len().min(EEXEC_CHUNK).min(out.eexec_budget);
            if !dec.done && take > 0 {
                // only what the decoder reads is charged
                out.eexec_budget -= dec.feed(&rest[..take], &mut buf);
                rest = &rest[take..];
            }
            let stopped = !dec.done && !rest.is_empty() && out.eexec_budget == 0;
            let last = dec.done || rest.is_empty() || stopped;
            if stopped {
                // never a silent pass: what is beyond the budget stays unchecked, and says so
                out.dynamic(self.base + d.len() - rest.len(), t!("scan.eexec_long"));
            }
            if close.is_none()
                && let Some(p) = find(&buf, b"closefile", sfrom)
            {
                close = Some(drained + p + b"closefile".len());
            }
            sfrom = buf.len().saturating_sub(b"closefile".len() - 1);
            let used = check_font_chunk(&buf, from, last, self.base + s, out);
            if last {
                break;
            }
            let keep = used.saturating_sub(1); // one byte of context stays
            buf.drain(..keep);
            drained += keep;
            from = used - keep;
            sfrom = sfrom.saturating_sub(keep);
        }
        let e = match close {
            Some(cut) => {
                // where that is in the ciphertext (the first four plain bytes are the lead-in)
                let cipher_end = if hex { hex_offset(&d[s..], (cut + 4) * 2) } else { cut + 4 };
                (s + cipher_end).min(d.len())
            }
            None => d.len(),
        };
        self.skipped.push((s, e));
        e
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
                    out.add(self.base + s + w0, t!("scan.hidden_word", word = String::from_utf8_lossy(w).into_owned()));
                }
            } else {
                if blk[i] == b'%'
                    && let Some(dev) = device_at(&blk[i..])
                {
                    out.add(self.base + s + i, t!("scan.hidden_device", dev = dev.to_string()));
                }
                i += 1;
            }
        }
    }

    fn dynf(&self, at: usize, out: &mut Out, what: impl Into<String>) {
        out.dynamic(self.base + at, what);
    }

    /// The `k`th token back (1 = the last one).
    fn prev(&self, k: usize) -> Option<&Tok<'a>> {
        self.hist.len().checked_sub(k).and_then(|i| self.hist.get(i))
    }

    fn prev_word(&self, k: usize, w: &[u8]) -> bool {
        matches!(self.prev(k), Some(Tok::Word(x)) if *x == w)
    }

    fn dict_recent(&self, within: usize) -> bool {
        self.last_dict_src.is_some_and(|c| self.ctr.saturating_sub(c) <= within)
    }

    fn token(&mut self, t: Tok<'a>, at: usize, out: &mut Out) {
        self.ctr += 1;
        // the name under which a procedure is stored: `/p { ... } def`
        if let Some(name) = self.pending_name.take() {
            match &t {
                Tok::Word(w) if *w == b"bind" => self.pending_name = Some(name),
                Tok::Word(w) if !PS_CONTROL.iter().any(|c| c.as_bytes() == *w) && self.proc_names.len() < 100_000 => {
                    self.proc_names.insert(name);
                }
                _ => {}
            }
        }
        // currentfile may only feed an ASCII85/ASCIIHex filter (or `cvx`)
        match (&t, self.cf) {
            (Tok::Lit(n), 1) if *n == b"ASCII85Decode" || *n == b"A85" => {
                self.cf = 2;
                self.pend_a85 = true;
            }
            (Tok::Lit(n), 1) if *n == b"ASCIIHexDecode" || *n == b"AHx" => {
                self.cf = 2;
                self.pend_hex = true;
            }
            // `currentfile cvx exec` runs what follows in the clear (the
            // scanner reads it too); `currentfile eexec` is a font
            (Tok::Word(w), 1) if *w == b"cvx" || *w == b"eexec" => self.cf = 0,
            // a DSC prolog may read the job stream with its own procedures
            // (`currentfile buf readline`): documented as a residual risk,
            // the named operations are found wherever the bytes are read
            (Tok::Word(_), 1) if self.idioms => self.cf = 0,
            (_, 1) => {
                self.dynf(at, out, t!("scan.currentfile"));
                self.cf = 0;
            }
            (Tok::Word(w), 2) if *w == b"filter" => self.cf = 0,
            (_, 2) => {
                self.dynf(at, out, t!("scan.currentfile_chain"));
                self.cf = 0;
            }
            _ => {}
        }
        match &t {
            Tok::Word(w) => self.word(w, at, out),
            Tok::Lit(n) => {
                let name = String::from_utf8_lossy(n).into_owned();
                if name.to_ascii_lowercase().contains("password") {
                    out.add(self.base + at, t!("scan.name_password", name = name.as_str()));
                } else if PS_DYNAMIC_NAMES.contains(&name.as_str()) {
                    self.dynf(at, out, t!("scan.name_dynamic", name = name.as_str()));
                }
                if is_dict_source(n) {
                    self.last_dict_src = Some(self.ctr);
                    if *n != b"currentdict" {
                        self.dict_watch = Some((n, 5));
                    }
                }
            }
            Tok::Str(s) if is_device(s) => {
                out.add(
                    self.base + at,
                    t!("scan.file_device", name = String::from_utf8_lossy(&s[..s.len().min(24)]).into_owned()),
                );
            }
            Tok::Open(b'{') => {
                self.depth += 1;
                let dict = matches!(self.prev(1), Some(Tok::Word(x) | Tok::Lit(x)) if is_dict_source(x));
                let name = match self.prev(1) {
                    Some(Tok::Lit(x)) => Some(x.to_vec()),
                    _ => None,
                };
                if self.stack.len() < 4096 {
                    self.stack.push((dict, name));
                } else {
                    self.overflow += 1;
                }
            }
            Tok::Close(b'}') => {
                self.depth = self.depth.saturating_sub(1);
                let info = if self.overflow > 0 {
                    self.overflow -= 1;
                    (false, None)
                } else {
                    self.stack.pop().unwrap_or((false, None))
                };
                self.closed_dict = info.0;
                self.pending_name = info.1;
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

    /// An executable word (or number).
    fn word(&mut self, w: &'a [u8], at: usize, out: &mut Out) {
        let after_proc = matches!(self.prev(1), Some(Tok::Close(b'}')));
        match w {
            b"currentfile" => self.cf = 1,
            b"cvx" => {
                let ok = matches!(self.prev(1), Some(Tok::Close(b']' | b'}')))
                    || self.prev_word(1, b"currentfile")
                    || (self.idioms && self.prev_word(1, b"version"));
                self.cvx_ok = ok;
                if !ok {
                    self.dynf(at, out, t!("scan.cvx"));
                }
            }
            b"exec" => {
                let ok = after_proc
                    || (self.prev_word(1, b"get") && self.get_ok)
                    || (self.prev_word(1, b"cvx") && self.cvx_ok);
                if !ok {
                    self.dynf(at, out, t!("scan.exec"));
                }
            }
            b"stopped" if !(after_proc || (self.idioms && self.prev_word(1, b"load"))) => {
                self.dynf(at, out, t!("scan.stopped"));
            }
            b"eexec" => {
                if self.idioms && self.in_font {
                    self.eexec_pending = true;
                } else {
                    self.dynf(at, out, t!("scan.eexec"));
                }
            }
            b"quit" => {
                if !(self.idioms && self.depth > 0) {
                    self.dynf(at, out, t!("scan.quit"));
                }
            }
            b"runlibfile" => {
                // in a DSC document a literal name of an ordinary library file is a driver idiom;
                // a computed name, a startup file (`Sys/...`, which `Sys/Start` is) or a device
                // path (`%disk0%...`) is not, whatever the header says
                let plain_name = matches!(self.prev(1), Some(Tok::Str(n))
                    if !n.is_empty() && !n.starts_with(b"Sys/") && !n.starts_with(b"/Sys/") && !n.contains(&b'%'));
                // (the one computed form that real drivers use: a resource name turned into a file
                // name, `... SB cvs runlibfile`, as in the Ghostscript and Vim CID font setups)
                if !(self.idioms && (plain_name || self.prev_word(1, b"cvs"))) {
                    self.dynf(at, out, t!("scan.runlibfile"));
                }
            }
            b"token" | b"run" | b"dictstack" | b"execuserobject" | b"internaldict" => {
                self.dynf(at, out, t!("scan.word_parse", word = String::from_utf8_lossy(w).into_owned()));
            }
            b"forall" => {
                if (after_proc && self.closed_dict) || self.dict_recent(3) {
                    self.dynf(at, out, t!("scan.forall"));
                }
            }
            b"get" => {
                let lit_key = matches!(self.prev(1), Some(Tok::Lit(_)));
                // `/key 2 copy known { get exec }`
                let idiom = matches!(self.prev(1), Some(Tok::Open(b'{')))
                    && self.prev_word(2, b"known")
                    && self.prev_word(3, b"copy");
                self.get_ok = lit_key || idiom;
                if !self.get_ok && self.dict_recent(6) {
                    self.dynf(at, out, t!("scan.dict_get"));
                }
            }
            b"load" | b"where" => {
                let computed = matches!(self.prev(1), Some(Tok::Str(_) | Tok::Hex))
                    || self.prev_word(1, b"cvs")
                    || self.prev_word(1, b"cvn")
                    || self.prev_word(1, b"getinterval");
                if computed {
                    self.dynf(at, out, t!("scan.load_name", word = String::from_utf8_lossy(w).into_owned()));
                }
            }
            b"put" | b"putinterval" => {
                if let Some(Tok::Word(c)) = self.prev(3)
                    && (*c == b"load" || self.proc_names.contains(*c))
                {
                    self.dynf(
                        at,
                        out,
                        t!(
                            "scan.put_proc",
                            word = String::from_utf8_lossy(w).into_owned(),
                            proc = String::from_utf8_lossy(c).into_owned()
                        ),
                    );
                }
                self.check_dict_write(w, at, out);
            }
            b"file" => self.check_file(at, out),
            b"def" | b"store" | b"undef" | b"begin" => self.check_dict_write(w, at, out),
            _ => {}
        }
        if is_dict_source(w) {
            self.last_dict_src = Some(self.ctr);
            if w != b"currentdict" {
                self.dict_watch = Some((w, 5));
            }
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
                    out.add(self.base + at, t!("scan.file_write_mode"));
                }
            }
            Some(_) => out.add(self.base + at, t!("scan.file_writing")),
            None => self.dynf(at, out, t!("scan.file_mode_computed")),
        }
    }

    fn check_dict_write(&mut self, w: &[u8], at: usize, out: &mut Out) {
        let Some((dict, _)) = self.dict_watch else { return };
        let dname = String::from_utf8_lossy(dict).into_owned();
        let w = String::from_utf8_lossy(w).into_owned();
        // `systemdict begin` / `serverdict begin` open the dictionary for
        // writing (operators can be redefined)
        if dname != "statusdict" && w == "begin" {
            self.dynf(at, out, t!("scan.write_redefine", dict = dname.as_str(), word = w.as_str()));
        } else if matches!(w.as_str(), "put" | "def" | "store" | "undef") {
            let key_ok = dname == "statusdict"
                && matches!(self.prev(2), Some(Tok::Lit(k)) if STATUSDICT_KEYS.iter().any(|a| a.as_bytes() == *k));
            if !key_ok {
                self.dynf(at, out, t!("scan.write_key", dict = dname.as_str(), word = w.as_str()));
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
                    out.add(self.base + s, t!("scan.word_found", word = String::from_utf8_lossy(w).into_owned()));
                }
                continue;
            }
            if c == b'%'
                && let Some(dev) = device_at(&d[i..])
            {
                out.add(self.base + i, t!("scan.device_name", dev = dev.to_string()));
            }
            if !binary_seen && c < 0x20 && !is_ps_ws(c) {
                binary_seen = true;
                out.dynamic(self.base + i, t!("scan.bin_in_ps"));
            }
            i += 1;
        }
    }
}

/// The offset just after the `nibbles`-th hex digit of `c` (white space is skipped).
fn hex_offset(c: &[u8], nibbles: usize) -> usize {
    let mut n = 0;
    for (i, &b) in c.iter().enumerate() {
        if b.is_ascii_hexdigit() {
            n += 1;
            if n >= nibbles {
                return i + 1;
            }
        }
    }
    c.len()
}

/// The decryption of the encrypted part of a Type 1 font (Adobe Type 1 Font Format, chapter 7:
/// key 55665), fed piece by piece. Hex form when the first four bytes are hex digits; it ends
/// at the first byte that is neither a hex digit nor white space.
struct EexecDecoder {
    r: u16,
    /// lead-in bytes still to drop
    lead: usize,
    hex: bool,
    hi: Option<u8>,
    done: bool,
}

impl EexecDecoder {
    fn new(hex: bool) -> Self {
        EexecDecoder { r: 55665, lead: 4, hex, hi: None, done: false }
    }

    fn byte(&mut self, cb: u8, out: &mut Vec<u8>) {
        let p = cb ^ (self.r >> 8) as u8;
        self.r = (cb as u16).wrapping_add(self.r).wrapping_mul(52845).wrapping_add(22719);
        if self.lead > 0 {
            self.lead -= 1;
        } else {
            out.push(p);
        }
    }

    /// Decrypts `c`; returns how many of its bytes were read (all, or up to the byte that ends
    /// the section).
    fn feed(&mut self, c: &[u8], out: &mut Vec<u8>) -> usize {
        if !self.hex {
            for &b in c {
                self.byte(b, out);
            }
            return c.len();
        }
        for (i, &b) in c.iter().enumerate() {
            let n = match b {
                b'0'..=b'9' => b - b'0',
                b'a'..=b'f' => b - b'a' + 10,
                b'A'..=b'F' => b - b'A' + 10,
                x if is_ps_ws(x) => continue,
                _ => {
                    self.done = true;
                    return i;
                }
            };
            match self.hi.take() {
                Some(h) => self.byte(h << 4 | n, out),
                None => self.hi = Some(n),
            }
        }
        c.len()
    }
}

/// All of the plain text of a Type 1 font's encrypted part at once (tests).
#[cfg(test)]
fn eexec_decrypt(c: &[u8]) -> Vec<u8> {
    let mut dec = EexecDecoder::new(c.len() >= 4 && c[..4].iter().all(u8::is_ascii_hexdigit));
    let mut v = Vec::new();
    dec.feed(c, &mut v);
    v
}

/// The plain text of an embedded font program, piece by piece: the named device operations
/// anywhere, and the words that make code, as separate words.
///
/// One piece of that plain text, from `from` (`p[from - 1]` is the byte before it, for the word
/// borders). Unless `last`, a word that may go on in the next piece, and a `%` too close to the
/// end to see a device name, are left for the next piece. Returns how far it got.
fn check_font_chunk(p: &[u8], from: usize, last: bool, at: usize, out: &mut Out) -> usize {
    // no word that matters is longer, and no device name either
    const LONGEST: usize = 4096;
    let sep = |b: u8| is_ps_ws(b) || is_delim(b);
    let mut i = from;
    while i < p.len() && !out.full() {
        if is_word(p[i]) {
            let s = i;
            while i < p.len() && is_word(p[i]) {
                i += 1;
            }
            if i == p.len() && !last && i - s <= LONGEST {
                return s;
            }
            let w = &p[s..i];
            let bounded = (s == 0 || sep(p[s - 1])) && (i == p.len() || sep(p[i]));
            if w.len() >= 7 && PS_HARD.iter().any(|h| h.as_bytes() == w) {
                out.add(at, t!("scan.font_word", word = String::from_utf8_lossy(w).into_owned()));
            } else if bounded
                && [&b"cvx"[..], b"cvn", b"token", b"dictstack", b"runlibfile", b"execuserobject"].contains(&w)
            {
                out.dynamic(at, t!("scan.font_word", word = String::from_utf8_lossy(w).into_owned()));
            }
            continue;
        }
        if p[i] == b'%' {
            if !last && p.len() - i < LONGEST {
                return i;
            }
            if let Some(dev) = device_at(&p[i..]) {
                out.add(at, t!("scan.font_device", dev = dev.to_string()));
            }
        }
        i += 1;
    }
    if out.full() { p.len() } else { i }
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

    // Round 2.

    #[test]
    fn high_bytes_in_strings_and_comments_are_not_binary_tokens() {
        assert!(scan(b"%!PS\n(caf\xe9 \x92 ok) pop % comment \x92\x93\n").is_empty());
        assert!(bad(b"%!PS\n1 \x93 pop\n"));
        assert!(bad(b"%!PS\n/\x92 pop\n"));
    }

    #[test]
    fn the_first_enter_language_wins_and_later_ones_do_not_hide_anything() {
        let evil = b"<< /Password 0 >> setsystemparams\r\n";
        for names in [("POSTSCRIPT", "PCL"), ("PCL", "POSTSCRIPT"), ("PCL", "KPDL3"), ("PCLXL", "BR-SCRIPT3")] {
            let mut d = format!("\x1b%-12345X@PJL ENTER LANGUAGE={}\r\n@PJL ENTER LANGUAGE={}\r\n", names.0, names.1)
                .into_bytes();
            d.extend_from_slice(evil);
            assert!(bad(&d), "{names:?}");
        }
    }

    #[test]
    fn postscript_clones_are_scanned_as_postscript() {
        for lang in ["KPDL3", "BR-SCRIPT3", "PS3", "POSTSCRIPT3", "Adobe PostScript"] {
            let d = format!("\x1b%-12345X@PJL ENTER LANGUAGE={lang}\r\n0 startjob\r\n");
            assert!(bad(d.as_bytes()), "{lang}");
            let ok = format!("\x1b%-12345X@PJL ENTER LANGUAGE={lang}\r\n72 72 moveto (hi) show showpage\r\n");
            assert!(!bad(ok.as_bytes()), "{lang}");
        }
    }

    #[test]
    fn an_unknown_language_gets_the_strictest_scan() {
        axross_printer_core::use_english_for_tests();
        // no DSC idiom is accepted, and the segment itself is reported
        let d = b"\x1b%-12345X@PJL ENTER LANGUAGE=ZZZ9\r\n%!PS-Adobe-3.0\n/g {version cvx exec} def\n";
        let f = scan(d);
        assert!(f.iter().any(|x| x.what.contains("does not know")), "{f:?}");
        assert!(f.iter().any(|x| x.what.contains("cvx")), "{f:?}");
        // a known raster language is not scanned as PostScript
        assert!(scan(b"\x1b%-12345X@PJL ENTER LANGUAGE=PCL3GUI\r\n\x00\x01\x02 setsystemp \x03").is_empty());
    }

    #[test]
    fn the_idiom_allow_list_needs_a_dsc_document() {
        let idiom = b"/gt38? mark {version cvx exec} stopped {cleartomark true} {pop false} ifelse def\n";
        let mut dsc = b"%!PS-Adobe-3.0\n%%EndComments\n".to_vec();
        dsc.extend_from_slice(idiom);
        assert!(scan(&dsc).is_empty(), "{:?}", scan(&dsc));
        let mut plain = b"%!PS\n".to_vec();
        plain.extend_from_slice(idiom);
        assert!(bad(&plain));
        // quit inside an error procedure, but not at the top level
        assert!(!bad(b"%!PS-Adobe-3.0\n/Fatal { showpage quit } def\n"));
        assert!(bad(b"%!PS-Adobe-3.0\nquit\n"));
        assert!(bad(b"%!PS\n/Fatal { showpage quit } def\n"));
    }

    #[test]
    fn dynamic_findings_are_dynamic_and_named_operations_hard() {
        let f = scan(b"%!PS\nsystemdict { pop pop } forall\n");
        assert!(!f.is_empty() && f.iter().all(|x| x.class == Class::Dynamic), "{f:?}");
        let f = scan(b"%!PS\n0 startjob\n");
        assert!(f.iter().all(|x| x.class == Class::Hard), "{f:?}");
        // both at once: both classes are reported
        let f = scan(b"%!PS\nsystemdict { pop pop } forall 0 startjob\n");
        assert!(f.iter().any(|x| x.class == Class::Hard) && f.iter().any(|x| x.class == Class::Dynamic));
    }

    #[test]
    fn a_computed_get_from_a_dictionary_source_is_dynamic() {
        assert!(bad(b"%!PS\nsystemdict /k load get pop\n"));
        // a literal key is visible text, and names are found anywhere
        assert!(!bad(b"%!PS\nsystemdict /languagelevel get pop\n"));
        assert!(bad(b"%!PS\nsystemdict /setsystemparams get pop\n"));
        assert!(bad(b"%!PS\ncurrentdict { pop pop } forall\n"));
        assert!(!bad(b"%!PS\n[1 2 3] { pop } forall\n"));
    }

    #[test]
    fn an_eexec_font_is_decrypted_and_checked() {
        // the tests of the corpus build real fonts; here: a blob that is not
        // a font inside a font resource is still decrypted, not trusted
        let mut d = b"%!PS-Adobe-3.0\n%%BeginResource: font X\ncurrentfile eexec\n".to_vec();
        d.extend((0..4000u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8));
        d.extend_from_slice(b"\n");
        d.extend_from_slice(&[b'0'; 64]);
        d.extend_from_slice(b"\ncleartomark\n%%EndResource\n");
        assert!(scan(&d).is_empty(), "{:?}", scan(&d));
    }

    /// Encrypt a Type 1 `eexec` section (key 55665, four lead-in bytes); where `zero` says so
    /// the plain byte is chosen that makes the cipher byte 0 (the attacker's trick).
    fn eexec_encrypt(plain: &[u8], zero: impl Fn(usize) -> bool) -> Vec<u8> {
        let mut r: u16 = 55665;
        let mut out = Vec::new();
        for (i, &p) in b"abcd".iter().chain(plain.iter()).enumerate() {
            let k = (r >> 8) as u8;
            let c = if i >= 4 && zero(i - 4) { 0 } else { p ^ k };
            out.push(c);
            r = (c as u16).wrapping_add(r).wrapping_mul(52845).wrapping_add(22719);
        }
        out
    }

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn a_zero_run_inside_the_eexec_section_does_not_end_it() {
        // JUNK%AAA, 32 cipher zeros (64 hex '0'), then the payload: the printer decrypts all of it
        let payload = b"\n/f systemdict def f /setsystemparams get exec (%disk0%x)(w) file\n";
        let mut found = false;
        for pad in 0..200usize {
            let mut plain = b"JUNK%".to_vec();
            plain.extend(std::iter::repeat_n(b'A', pad));
            let zs = plain.len();
            plain.extend([0u8; 32]);
            plain.extend_from_slice(payload);
            let cipher = eexec_encrypt(&plain, |i| (zs..zs + 32).contains(&i));
            // the keystream bytes of the zero run must not end the comment (no \n, \r)
            let dec = eexec_decrypt(hex(&cipher).as_bytes());
            if dec[zs..zs + 32].iter().any(|b| matches!(b, b'\n' | b'\r' | 0x0c)) {
                continue;
            }
            let mut d = b"%!PS-Adobe-3.0\n%%BeginResource: font X\ncurrentfile eexec\n".to_vec();
            d.extend_from_slice(hex(&cipher).as_bytes());
            assert!(hex(&cipher).contains(&"0".repeat(64)), "the zero run is in the file");
            d.extend_from_slice(b"\n");
            d.extend_from_slice("0".repeat(512).as_bytes());
            d.extend_from_slice(b"\ncleartomark\n%%EndResource\n");
            assert!(bad(&d), "the payload after a zero run must be found");
            // the same bytes in binary form
            let mut b = b"%!PS-Adobe-3.0\n%%BeginResource: font X\ncurrentfile eexec\n".to_vec();
            b.extend_from_slice(&cipher);
            b.extend_from_slice(b"\n%%EndResource\n");
            assert!(bad(&b));
            found = true;
            break;
        }
        assert!(found, "a suitable pad exists");
    }

    #[test]
    fn a_closefile_that_is_not_the_end_does_not_hide_the_rest() {
        // `(closefile) pop` early, the payload after it
        let plain = b"(closefile) pop\n/f systemdict def f /setsystemparams get exec\n".to_vec();
        let cipher = eexec_encrypt(&plain, |_| false);
        let mut d = b"%!PS-Adobe-3.0\n%%BeginResource: font X\ncurrentfile eexec\n".to_vec();
        d.extend_from_slice(&cipher);
        d.extend_from_slice(b"\n%%EndResource\n");
        assert!(bad(&d));
        // a real font end: encrypted program, closefile, then plain trailer
        let plain =
            b"/FontName /X def\ndup /Private 8 dict dup begin end readonly put\nmark currentfile closefile\n".to_vec();
        let cipher = eexec_encrypt(&plain, |_| false);
        let mut ok = b"%!PS-Adobe-3.0\n%%BeginResource: font X\ncurrentfile eexec\n".to_vec();
        ok.extend_from_slice(hex(&cipher).as_bytes());
        ok.extend_from_slice(b"\n");
        ok.extend_from_slice("0".repeat(512).as_bytes());
        ok.extend_from_slice(b"\ncleartomark\n%%EndResource\n");
        assert!(scan(&ok).is_empty(), "{:?}", scan(&ok));
        // and a payload after the real closefile in clear text is read as PostScript
        let mut tail = ok.clone();
        tail.extend_from_slice(b"systemdict /setsystemparams get exec\n");
        assert!(bad(&tail));
    }

    const FONT_HEAD: &[u8] = b"%!PS-Adobe-3.0\n%%BeginResource: font X\ncurrentfile eexec\n";
    const EEXEC_PAYLOAD: &[u8] = b"\n/f systemdict def f /setsystemparams get exec (%disk0%x)(w) file\n";

    fn font_job(plain: &[u8], as_hex: bool) -> Vec<u8> {
        let cipher = eexec_encrypt(plain, |_| false);
        let mut d = FONT_HEAD.to_vec();
        if as_hex {
            d.extend_from_slice(hex(&cipher).as_bytes());
        } else {
            d.extend_from_slice(&cipher);
        }
        d.extend_from_slice(b"\n%%EndResource\n");
        d
    }

    #[test]
    fn a_payload_after_64_mib_in_an_eexec_section_is_found() {
        // review 4, R2: 2 findings at the start, 0 after 64 MiB of blanks (the old window)
        assert!(scan(&font_job(EEXEC_PAYLOAD, false)).len() >= 2);
        let mut plain = vec![b' '; (64 << 20) + 1000];
        plain.extend_from_slice(EEXEC_PAYLOAD);
        let f = scan(&font_job(&plain, false));
        assert!(f.iter().any(|x| x.class == Class::Hard), "{f:?}");
        // and a bare `eexec` outside a font resource
        let mut d = b"%!PS\ncurrentfile eexec\n".to_vec();
        d.extend(eexec_encrypt(&plain, |_| false));
        assert!(!scan(&d).is_empty());
    }

    #[test]
    fn a_hex_payload_after_a_long_run_is_found_and_closefile_still_ends_the_section() {
        let mut plain = vec![b' '; 3 << 20];
        plain.extend_from_slice(EEXEC_PAYLOAD);
        assert!(bad(&font_job(&plain, true)));
        // a real closefile far out ends the section; the clear text after it is read as ever
        let mut plain = vec![b' '; 3 << 20];
        plain.extend_from_slice(b"\nmark currentfile closefile\n");
        let mut ok = font_job(&plain, true);
        assert!(scan(&ok).is_empty(), "{:?}", scan(&ok));
        ok.extend_from_slice(b"systemdict /setsystemparams get exec\n");
        assert!(bad(&ok));
    }

    #[test]
    fn the_decryption_in_chunks_sees_what_straddles_a_chunk_border() {
        // the words and the device name sit on every offset around the border of the pieces
        for (as_hex, border) in [(false, EEXEC_CHUNK - 4), (true, EEXEC_CHUNK / 2 - 4)] {
            for back in 0..40usize {
                let mut plain = vec![b' '; border - back];
                plain.extend_from_slice(EEXEC_PAYLOAD);
                let f = scan(&font_job(&plain, as_hex));
                assert!(f.iter().any(|x| x.class == Class::Hard), "hex {as_hex} back {back}: {f:?}");
                // one word, one device name, each cut by the border in turn
                let mut plain = vec![b' '; border - back];
                plain.extend_from_slice(b" setsystemparams ");
                assert!(bad(&font_job(&plain, as_hex)), "word, hex {as_hex} back {back}");
                let mut plain = vec![b' '; border - back];
                plain.extend_from_slice(b"(%disk0%x)");
                assert!(bad(&font_job(&plain, as_hex)), "device, hex {as_hex} back {back}");
            }
        }
    }

    #[test]
    fn hex_eexec_with_crlf_tabs_and_breaks_is_decrypted() {
        // review 4's variants: white space before the data and inside it
        let h = hex(&eexec_encrypt(EEXEC_PAYLOAD, |_| false));
        let mut d = b"%!PS-Adobe-3.0\n%%BeginResource: font X\ncurrentfile eexec\r\n\t".to_vec();
        d.extend_from_slice(h.as_bytes());
        assert!(bad(&d), "crlf and tab");
        let spaced: Vec<String> = h.as_bytes().chunks(8).map(|c| String::from_utf8_lossy(c).into_owned()).collect();
        let mut d = FONT_HEAD.to_vec();
        d.extend_from_slice(spaced.join(" \n").as_bytes());
        assert!(bad(&d), "breaks");
    }

    #[test]
    fn a_decryption_budget_that_runs_out_is_a_dynamic_finding_never_a_pass() {
        let mut plain = vec![b' '; 5000];
        plain.extend_from_slice(EEXEC_PAYLOAD);
        let d = font_job(&plain, false);
        let run = |budget| scan_with(&d, budget).0;
        let f = run(1000);
        assert!(f.iter().any(|x| x.class == Class::Dynamic && x.what == t!("scan.eexec_long")), "{f:?}");
        assert!(run(1 << 20).iter().all(|x| x.what != t!("scan.eexec_long")));
        // many sections that together use up the budget: the later ones are reported
        let mut many = Vec::new();
        for _ in 0..20 {
            many.extend_from_slice(&font_job(&vec![b' '; 4000], false));
        }
        assert!(scan_with(&many, 10_000).0.iter().any(|x| x.what == t!("scan.eexec_long")));
    }

    /// A scan with a budget of its own: the findings and what is left of the budget.
    fn scan_with(data: &[u8], budget: usize) -> (Vec<Finding>, usize) {
        let mut out = Out { v: Vec::new(), eexec_budget: budget };
        scan_into(data, &mut out);
        (out.v, out.eexec_budget)
    }

    /// `fonts` ordinary hex fonts (`closefile`, the zeros, `cleartomark`), then `page` bytes of
    /// page code.
    fn hex_font_job(fonts: usize, page: usize) -> Vec<u8> {
        let cipher = eexec_encrypt(b"/FontName /X def\nmark currentfile closefile\n", |_| false);
        let font = format!(
            "%%BeginResource: font X\ncurrentfile eexec\n{}\n{}\ncleartomark\n%%EndResource\n",
            hex(&cipher),
            "0".repeat(512)
        );
        let mut d = b"%!PS-Adobe-3.0\n".to_vec();
        for _ in 0..fonts {
            d.extend_from_slice(font.as_bytes());
        }
        let line = b"0 0 moveto 100 100 lineto stroke 12 (Hello world) show\n";
        for _ in 0..page / line.len() {
            d.extend_from_slice(line);
        }
        d.extend_from_slice(b"showpage\n%%EOF\n");
        d
    }

    #[test]
    fn many_hex_fonts_before_long_page_code_cost_only_the_fonts() {
        // review 5, F1: 30 fonts x 40 MB was charged as 1.2 GB and refused
        let d = hex_font_job(30, 40 << 20);
        let (f, left) = scan_with(&d, EEXEC_BUDGET);
        assert!(f.is_empty(), "{f:?}");
        assert!(EEXEC_BUDGET - left < 30 * 2048, "{}", EEXEC_BUDGET - left);
        // the two ways a job is judged both come from `scan`
        assert!(scan(&d).is_empty());
        // a budget that just covers the fonts is enough
        assert!(scan_with(&d, 30 * 2048).0.is_empty());
    }

    #[test]
    fn the_budget_bounds_the_work_of_many_and_repeated_sections() {
        let long = |f: &[Finding]| f.iter().any(|x| x.what == t!("scan.eexec_long"));
        // binary sections are decrypted to the end of their data, each one again
        let mut one = b"%!PS-Adobe-3.0\n".to_vec();
        for _ in 0..200 {
            one.extend_from_slice(&font_job(b"mark currentfile closefile\n", false)[15..]);
        }
        one.extend(std::iter::repeat_n(b' ', 4 << 20));
        // and the same again in many UEL segments: one budget for the whole job
        let mut job = Vec::new();
        for _ in 0..8 {
            job.extend_from_slice(UEL);
            job.extend_from_slice(&one);
        }
        let budget = 6 << 20;
        let t0 = std::time::Instant::now();
        let (f, left) = scan_with(&job, budget);
        assert!(long(&f) && left == 0, "{left} {f:?}");
        // 6 MiB to decrypt, not 8 segments x 64 sections x 4 MiB
        assert!(t0.elapsed().as_secs() < 30, "{:?}", t0.elapsed());
        // every segment on its own would fit: it is the sum that is bounded
        assert!(!long(&scan_with(&font_job(&vec![b' '; 4 << 20], false), budget).0));
        let mut two = Vec::new();
        for _ in 0..2 {
            two.extend_from_slice(UEL);
            two.extend_from_slice(&font_job(&vec![b' '; 4 << 20], false));
        }
        assert!(long(&scan_with(&two, budget).0));
        // white space inside a hex section is read, so it is charged
        let mut spaced = font_job(b"x", true);
        spaced.truncate(spaced.len() - b"\n%%EndResource\n".len());
        spaced.extend(std::iter::repeat_n(b' ', 1 << 20));
        assert!(long(&scan_with(&spaced, 1000).0));
    }

    #[test]
    fn hex_escaped_pdf_names_are_normalised() {
        for sub in ["/Subtype /PS", "/Subtype /#50S", "/Subtype /P#53", "/Sub#74ype /#50#53", "/Subtype\r\n/#50S"] {
            let d = format!("%PDF-1.4\n1 0 obj\n<< /Type /XObject {sub} /Length 1 >>\nstream\nx\nendstream\nendobj\n");
            assert!(bad(d.as_bytes()), "{sub}");
        }
        assert!(!bad(b"%PDF-1.4\n1 0 obj\n<< /Subtype /Image /Name /#50ST >>\nendobj\n"));
    }

    #[test]
    fn runlibfile_needs_a_plain_literal_name_even_in_a_dsc_document() {
        let dsc = |body: &str| format!("%!PS-Adobe-3.0\n{body}\n");
        assert!(bad(dsc("(Sys/Start) runlibfile").as_bytes()));
        assert!(bad(dsc("(%disk0%x.ps) runlibfile").as_bytes()));
        assert!(bad(dsc("name runlibfile").as_bytes()));
        assert!(!bad(dsc("/n 256 string def 1 index n cvs runlibfile").as_bytes()));
        assert!(!bad(dsc("(Lib/Procs.ps) runlibfile").as_bytes()));
        assert!(bad(b"%!PS\n(Lib/Procs.ps) runlibfile\n"));
    }

    #[test]
    fn pjl_after_any_control_byte_is_a_pjl_line() {
        for b in [
            &b"\x0c@PJL FSDOWNLOAD NAME=\"0:/x\"\r\n"[..],
            b"\x00@PJL DEFAULT PASSWORD=0\r\n",
            b"\x0b@PJL INITIALIZE\r\n",
        ] {
            assert!(bad(b), "{:?}", String::from_utf8_lossy(b));
        }
        assert!(!bad(b"text @PJL INITIALIZE in a sentence"));
    }

    #[test]
    fn a_bare_ps_marker_inside_other_data_is_found() {
        for m in ["%!Adobe-3.0", "%!", "%!PS"] {
            let d = format!("\x1bE\x1b&l26A text\n{m}\n0 startjob\n");
            assert!(bad(d.as_bytes()), "{m}");
        }
        // an embedded font header is not a program
        assert!(!bad(b"\x1bE data\n%!PS-AdobeFont-1.0: X\n"));
        assert!(!bad(b"\x1bE data\n%!FontType1-1.0: X\n"));
    }
}
