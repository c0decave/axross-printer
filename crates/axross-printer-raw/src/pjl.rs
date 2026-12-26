//! PJL: a typed job wrapper and read-only status queries (docs/DESIGN.md
//! 2.2, 5.4). Free-form PJL cannot be built from user input: only the
//! statements below exist, values are validated, and `DEFAULT`, the file
//! system, `INITIALIZE`, passwords and the like have no constructor at all.

use axross_printer_core::caps::{PrinterState, PrinterStatus};
use axross_printer_core::job::Duplex;
use axross_printer_core::{Error, Language, Result};

pub const UEL: &[u8] = b"\x1b%-12345X";

/// A value placed into a PJL line: no control characters, quotes, `@`, ESC
/// or `%`-sequences; at most 80 bytes; never empty.
pub fn check_value(v: &str) -> Result<&str> {
    if v.is_empty()
        || v.len() > 80
        || v.chars().any(|c| c.is_control() || matches!(c, '"' | '@' | '\u{1b}' | '%' | '\\') || !c.is_ascii())
    {
        return Err(Error::Usage(format!("not allowed in a PJL value: {v:?}")));
    }
    Ok(v)
}

/// The job settings that may be sent (job scope `SET`, never `DEFAULT`).
#[derive(Clone, Debug, Default)]
pub struct PjlJob {
    pub name: String,
    pub language: Option<Language>,
    pub copies: Option<u32>,
    pub duplex: Option<Duplex>,
    /// A PJL paper name (`A4`, `LETTER`, `LEGAL`).
    pub paper: Option<String>,
    pub resolution: Option<u32>,
}

/// A PJL paper name for a PWG/alias media name.
pub fn paper_name(media: &str) -> Option<&'static str> {
    let m = media.to_ascii_lowercase();
    Some(match m.as_str() {
        s if s.contains("a4") => "A4",
        s if s.contains("letter") => "LETTER",
        s if s.contains("legal") => "LEGAL",
        s if s.contains("a3") => "A3",
        s if s.contains("a5") => "A5",
        s if s.contains("executive") => "EXECUTIVE",
        s if s.contains("ledger") || s.contains("tabloid") => "LEDGER",
        _ => return None,
    })
}

impl PjlJob {
    pub fn header(&self) -> Result<Vec<u8>> {
        let mut h = Vec::new();
        h.extend_from_slice(UEL);
        let name = sanitize_name(&self.name);
        h.extend_from_slice(format!("@PJL JOB NAME=\"{name}\"\r\n").as_bytes());
        if let Some(c) = self.copies.filter(|c| *c > 1) {
            h.extend_from_slice(format!("@PJL SET QTY={}\r\n", c.min(999)).as_bytes());
        }
        match self.duplex {
            Some(Duplex::Long) => h.extend_from_slice(b"@PJL SET DUPLEX=ON\r\n@PJL SET BINDING=LONGEDGE\r\n"),
            Some(Duplex::Short) => h.extend_from_slice(b"@PJL SET DUPLEX=ON\r\n@PJL SET BINDING=SHORTEDGE\r\n"),
            Some(Duplex::Off) => h.extend_from_slice(b"@PJL SET DUPLEX=OFF\r\n"),
            None => {}
        }
        if let Some(p) = &self.paper {
            h.extend_from_slice(format!("@PJL SET PAPER={}\r\n", check_value(p)?).as_bytes());
        }
        if let Some(r) = self.resolution.filter(|r| (75..=2400).contains(r)) {
            h.extend_from_slice(format!("@PJL SET RESOLUTION={r}\r\n").as_bytes());
        }
        if let Some(l) = self.language {
            match l.pjl_language() {
                Some(name) => h.extend_from_slice(format!("@PJL ENTER LANGUAGE={name}\r\n").as_bytes()),
                None => return Err(Error::Usage(format!("{l} cannot be entered with PJL"))),
            }
        }
        Ok(h)
    }

    pub fn footer(&self) -> Vec<u8> {
        let mut f = Vec::new();
        f.extend_from_slice(UEL);
        f.extend_from_slice(format!("@PJL EOJ NAME=\"{}\"\r\n", sanitize_name(&self.name)).as_bytes());
        f.extend_from_slice(UEL);
        f
    }

    pub fn wrap(&self, payload: &[u8]) -> Result<Vec<u8>> {
        let mut v = self.header()?;
        v.extend_from_slice(payload);
        v.extend_from_slice(&self.footer());
        Ok(v)
    }
}

/// A job name for PJL: ASCII letters, digits and `. - _ space`, 40 characters.
pub fn sanitize_name(n: &str) -> String {
    let s: String = n
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ') { c } else { '_' })
        .take(40)
        .collect();
    if s.trim().is_empty() { "job".into() } else { s }
}

/// The read-only queries (the whole allow-list).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Query {
    Id,
    Status,
    Config,
    PageCount,
    Memory,
}

impl Query {
    pub fn name(self) -> &'static str {
        match self {
            Query::Id => "ID",
            Query::Status => "STATUS",
            Query::Config => "CONFIG",
            Query::PageCount => "PAGECOUNT",
            Query::Memory => "MEMORY",
        }
    }

    pub fn request(self) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(UEL);
        v.extend_from_slice(format!("@PJL INFO {}\r\n", self.name()).as_bytes());
        v.extend_from_slice(UEL);
        v
    }
}

/// An `@PJL INFO x` answer: the lines after the echo, up to the form feed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    pub category: String,
    pub lines: Vec<String>,
}

pub const MAX_REPLY: usize = 16 * 1024;

/// Parse one answer. Returns `None` when the bytes hold no complete PJL
/// reply (yet). Bounded: at most 16 KiB and 256 lines are looked at.
pub fn parse_reply(b: &[u8]) -> Option<Reply> {
    let b = &b[..b.len().min(MAX_REPLY)];
    let start = b.windows(5).position(|w| w == b"@PJL ")?;
    let end = b[start..].iter().position(|&c| c == 0x0c)? + start;
    let text = String::from_utf8_lossy(&b[start..end]);
    let mut lines = text.lines().map(|l| axross_printer_core::text::sanitize(l.trim(), 200)).filter(|l| !l.is_empty());
    let first = lines.next()?;
    let rest = first.strip_prefix("@PJL ")?;
    let category = rest.to_string();
    Some(Reply { category, lines: lines.take(256).collect() })
}

/// `KEY=value` lines to pairs (quotes stripped).
pub fn key_values(lines: &[String]) -> Vec<(String, String)> {
    lines
        .iter()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.trim().trim_matches('"').to_string()))
        .collect()
}

/// The page description languages of an `INFO CONFIG` answer
/// (`LANGUAGES=PCL PCLXL POSTSCRIPT` or one per line).
pub fn languages_of(r: &Reply) -> Vec<Language> {
    let mut v = Vec::new();
    let mut add = |s: &str| {
        for tok in s.split([' ', ',', ';']) {
            if let Some(l) = Language::from_probe_name(tok)
                && !v.contains(&l)
            {
                v.push(l);
            }
        }
    };
    let mut in_languages = false;
    for l in &r.lines {
        let up = l.to_ascii_uppercase();
        if let Some(rest) = up.strip_prefix("LANGUAGES=").or_else(|| up.strip_prefix("LANGUAGES ")) {
            add(rest);
            in_languages = true;
        } else if in_languages && !l.contains('=') && l.starts_with(char::is_whitespace) {
            add(&up);
        } else {
            in_languages = false;
        }
    }
    v
}

/// `INFO STATUS` / `USTATUS DEVICE` to a printer status.
pub fn status_of(r: &Reply) -> PrinterStatus {
    let kv = key_values(&r.lines);
    let get = |k: &str| kv.iter().find(|(a, _)| a.eq_ignore_ascii_case(k)).map(|(_, v)| v.clone());
    let code = get("CODE").and_then(|c| c.parse::<u32>().ok());
    let online = get("ONLINE").map(|v| v.eq_ignore_ascii_case("TRUE"));
    let state = match (code, online) {
        (_, Some(false)) => PrinterState::Stopped,
        (Some(c), _) if c / 1000 == 10 && (c == 10023 || c == 10024) => PrinterState::Processing,
        (Some(c), _) if c / 1000 == 10 => PrinterState::Idle,
        (Some(c), _) if c >= 30000 => PrinterState::Stopped,
        (Some(c), _) if (11000..20000).contains(&c) => PrinterState::Idle,
        _ => PrinterState::Unknown,
    };
    PrinterStatus {
        state,
        reasons: code.map(|c| vec![format!("pjl-code-{c}")]).unwrap_or_default(),
        message: axross_printer_core::text::sanitize(&get("DISPLAY").unwrap_or_default(), 120),
        accepting_jobs: online,
        sources: vec!["pjl".into()],
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_and_footer() {
        let j = PjlJob {
            name: "my \"doc\"\r\n@PJL RESET".into(),
            language: Some(Language::Pclxl),
            copies: Some(3),
            duplex: Some(Duplex::Long),
            paper: Some("A4".into()),
            resolution: Some(600),
        };
        let h = String::from_utf8(j.header().unwrap()).unwrap();
        assert!(h.starts_with("\x1b%-12345X@PJL JOB NAME=\"my _doc____PJL RESET\"\r\n"));
        assert!(h.contains("@PJL SET QTY=3\r\n"));
        assert!(h.contains("@PJL SET DUPLEX=ON\r\n@PJL SET BINDING=LONGEDGE\r\n"));
        assert!(h.contains("@PJL SET PAPER=A4\r\n"));
        assert!(h.ends_with("@PJL ENTER LANGUAGE=PCLXL\r\n"));
        // the job name could not smuggle a statement in
        assert_eq!(h.matches("@PJL").count(), 7, "{h:?}");
        let f = j.footer();
        assert!(f.starts_with(UEL) && f.ends_with(UEL));
    }

    #[test]
    fn values_are_validated() {
        assert!(check_value("A4").is_ok());
        for bad in ["", "A\r\nB", "A\"B", "A@B", "\u{1b}", "ä", "A%B"] {
            assert!(check_value(bad).is_err(), "{bad:?}");
        }
        let j = PjlJob { name: "x".into(), paper: Some("A4\r\n@PJL FSDELETE".into()), ..Default::default() };
        assert!(j.header().is_err());
    }

    #[test]
    fn no_forbidden_statement_can_be_built() {
        // exhaustive over what the builder can emit for hostile inputs
        let nasty = ["\r\n@PJL FSDELETE NAME=\"0:/x\"", "\"\r\n@PJL DEFAULT", "\u{1b}%-12345X@PJL INITIALIZE"];
        for n in nasty {
            let j = PjlJob { name: n.into(), copies: Some(2), duplex: Some(Duplex::Short), ..Default::default() };
            let h = String::from_utf8(j.header().unwrap()).unwrap();
            let all = format!("{h}{}", String::from_utf8(j.footer()).unwrap());
            for forbidden in [
                "FSDELETE",
                "FSDOWNLOAD",
                "FSUPLOAD",
                "DEFAULT",
                "INITIALIZE",
                "RESET",
                "PASSWORD",
                "DMCMD",
                "OPMSG",
                "STMSG",
            ] {
                // the neutralised name may still contain the word as text inside the quoted name
                let in_name = all.lines().filter(|l| l.contains(forbidden)).all(|l| {
                    l.starts_with("\x1b%-12345X@PJL JOB NAME=\"")
                        || l.starts_with("@PJL EOJ NAME=\"")
                        || l.starts_with("\x1b%-12345X@PJL EOJ NAME=\"")
                        || l.starts_with("@PJL JOB NAME=\"")
                });
                assert!(in_name, "{forbidden} in {all:?}");
            }
            for l in all.split("\r\n") {
                let l = l.trim_start_matches("\x1b%-12345X");
                if let Some(rest) = l.strip_prefix("@PJL ") {
                    let verb = rest.split(' ').next().unwrap();
                    assert!(["JOB", "SET", "ENTER", "EOJ"].contains(&verb), "{l:?}");
                }
            }
        }
    }

    #[test]
    fn replies() {
        let r = parse_reply(b"\x1b%-12345X@PJL INFO ID\r\n\"HP LaserJet\"\r\n\x0c").unwrap();
        assert_eq!(r.category, "INFO ID");
        assert_eq!(r.lines, vec!["\"HP LaserJet\""]);
        assert!(parse_reply(b"@PJL INFO ID\r\nno form feed").is_none());
        assert!(parse_reply(b"nothing").is_none());
        let cfg = parse_reply(b"@PJL INFO CONFIG\r\nLANGUAGES=PCL PCLXL POSTSCRIPT\r\nMEMORY=64MB\r\n\x0c").unwrap();
        assert_eq!(languages_of(&cfg), vec![Language::Pcl, Language::Pclxl, Language::PostScript]);
        let st = parse_reply(b"@PJL INFO STATUS\r\nCODE=10001\r\nDISPLAY=\"Ready\"\r\nONLINE=TRUE\r\n\x0c").unwrap();
        let s = status_of(&st);
        assert_eq!(s.state, PrinterState::Idle);
        assert_eq!(s.message, "Ready");
        let st =
            parse_reply(b"@PJL INFO STATUS\r\nCODE=40022\r\nDISPLAY=\"PAPER JAM\"\r\nONLINE=TRUE\r\n\x0c").unwrap();
        assert_eq!(status_of(&st).state, PrinterState::Stopped);
    }

    #[test]
    fn mutated_replies_never_panic() {
        let base = b"\x1b%-12345X@PJL INFO CONFIG\r\nLANGUAGES=PCL PCLXL\r\n  POSTSCRIPT\r\nCODE=1\r\n\x0c".to_vec();
        let mut seed = 7u32;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        for _ in 0..20000 {
            let mut m = base.clone();
            for _ in 0..3 {
                let i = rnd() as usize % m.len();
                m[i] = rnd() as u8;
            }
            if let Some(r) = parse_reply(&m) {
                let _ = languages_of(&r);
                let _ = status_of(&r);
            }
        }
        // a giant reply is bounded
        let mut big = b"@PJL INFO X\r\n".to_vec();
        big.extend(std::iter::repeat_n(b'a', 1 << 20));
        assert!(parse_reply(&big).is_none());
    }
}
