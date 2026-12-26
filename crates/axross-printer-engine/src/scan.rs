//! The passthrough scanner (docs/DESIGN.md 5.4): a ready-made `.ps`, `.pcl`
//! or `.prn` file is looked through before it goes to a printer. PJL
//! statements outside the allow-list and PostScript that writes to the
//! printer's disk or its system parameters are refused unless the user
//! passes `--allow-printer-control`.

/// PJL variables a job may `SET` (job scope).
const SET_ALLOWED: &[&str] = &[
    "COPIES",
    "QTY",
    "DUPLEX",
    "BINDING",
    "PAPER",
    "ORIENTATION",
    "RENDERMODE",
    "RESOLUTION",
    "OUTBIN",
    "MEDIASOURCE",
    "MEDIATYPE",
    "PLANESINUSE",
    "JOBNAME",
    "PLEX",
];
const PJL_ALLOWED: &[&str] =
    &["JOB", "EOJ", "ENTER", "COMMENT", "INFO", "INQUIRE", "ECHO", "USTATUS", "USTATUSOFF", "EJECT"];

/// PostScript operators that reach beyond the page.
const PS_FORBIDDEN: &[&str] = &[
    "setsystemparams",
    "setdevparams",
    "exitserver",
    "startjob",
    "initializedisk",
    "deletefile",
    "renamefile",
    "setuserparams",
    "setrealtime",
    "setpagedevice_password",
    "filenameforall",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub offset: usize,
    pub what: String,
}

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

pub fn scan(data: &[u8]) -> Vec<Finding> {
    let mut out = Vec::new();
    // PJL
    let mut i = 0;
    while let Some(p) = find_pjl(data, i) {
        i = p + 4;
        // the statement up to the line end
        let end = data[p..]
            .iter()
            .position(|&c| c == b'\n' || c == b'\r' || c == 0x1b)
            .map(|e| p + e)
            .unwrap_or(data.len().min(p + 200));
        let line = String::from_utf8_lossy(&data[p + 4..end.min(p + 400)]).to_string();
        let mut words = line.split_whitespace();
        let verb = words.next().unwrap_or("").to_ascii_uppercase();
        if verb.is_empty() {
            continue;
        }
        if !PJL_ALLOWED.contains(&verb.as_str()) && verb != "SET" {
            out.push(Finding { offset: p, what: format!("PJL statement @PJL {verb}") });
        } else if verb == "SET" {
            let var = words.next().unwrap_or("").split('=').next().unwrap_or("").to_ascii_uppercase();
            if !SET_ALLOWED.contains(&var.as_str()) {
                out.push(Finding { offset: p, what: format!("PJL @PJL SET {var}") });
            }
        } else if verb == "ENTER" {
            // @PJL ENTER LANGUAGE=x is the way into the page language
            let rest = line.to_ascii_uppercase();
            if !rest.contains("LANGUAGE") {
                out.push(Finding { offset: p, what: "PJL ENTER without LANGUAGE".into() });
            }
        }
        if out.len() > 50 {
            return out;
        }
    }
    // PostScript operators (only where the data looks like PostScript)
    if data.windows(4).take(4096).any(|w| w == b"%!PS") {
        for op in PS_FORBIDDEN {
            let mut j = 0;
            while let Some(p) = find(data, op.as_bytes(), j) {
                j = p + op.len();
                let before_ok = p == 0 || !is_word(data[p - 1]);
                let after_ok = data.get(p + op.len()).is_none_or(|b| !is_word(*b));
                if before_ok && after_ok {
                    out.push(Finding { offset: p, what: format!("PostScript operator {op}") });
                    break;
                }
            }
        }
        // writing files: `(...) (w) file` or `(a) file`, and the device paths of the printer's disk
        for pat in [&b"(w) file"[..], b"(a) file", b"(w+) file", b"(%disk", b"(%rom%"] {
            if let Some(p) = find(data, pat, 0) {
                out.push(Finding { offset: p, what: format!("PostScript {}", String::from_utf8_lossy(pat)) });
            }
        }
    }
    out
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_jobs_pass() {
        let ok = b"\x1b%-12345X@PJL JOB NAME=\"x\"\r\n@PJL SET COPIES=2\r\n@PJL ENTER LANGUAGE=POSTSCRIPT\r\n%!PS-Adobe-3.0\n/Helvetica findfont 12 scalefont setfont 72 700 moveto (hi) show showpage\n\x1b%-12345X@PJL EOJ\r\n";
        assert!(scan(ok).is_empty(), "{:?}", scan(ok));
        assert!(scan(b"\x1bE\x1b&l26A plain pcl").is_empty());
    }

    #[test]
    fn dangerous_pjl_is_found() {
        for bad in [
            &b"@PJL FSDOWNLOAD FORMAT:BINARY SIZE=1 NAME=\"0:/x\"\r\n"[..],
            b"@PJL DEFAULT PASSWORD=0\r\n",
            b"@PJL INITIALIZE\r\n",
            b"@PJL SET SERVICEMODE=HPBOOT\r\n",
            b"@PJL DMCMD ASCIIHEX=\"00\"\r\n",
            b"@PJL OPMSG DISPLAY=\"x\"\r\n",
            b"@PJL RESET\r\n",
            b"@pjl fsdelete name=\"0:/x\"\r\n",
        ] {
            let f = scan(bad);
            assert!(!f.is_empty(), "{:?}", String::from_utf8_lossy(bad));
        }
    }

    #[test]
    fn dangerous_postscript_is_found() {
        for bad in [
            &b"%!PS\n<< /Password 0 >> setsystemparams\n"[..],
            b"%!PS\n0 startjob pop\n",
            b"%!PS\n(%disk0%x) (w) file closefile\n",
            b"%!PS\n(x) deletefile\n",
            b"%!PS\nserverdict begin 0 exitserver\n",
        ] {
            assert!(!scan(bad).is_empty(), "{:?}", String::from_utf8_lossy(bad));
        }
        // words that only contain an operator name are fine
        assert!(scan(b"%!PS\n/mystartjobber 1 def\n").is_empty());
        // the scan only applies to PostScript data
        assert!(scan(b"binary startjob data").is_empty());
    }

    #[test]
    fn bounded_on_huge_junk() {
        let junk = b"@PJL ".repeat(200_000);
        let t = std::time::Instant::now();
        let f = scan(&junk);
        assert!(f.len() <= 51 && t.elapsed().as_secs() < 5);
    }
}
