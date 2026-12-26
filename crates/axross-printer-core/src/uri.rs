//! Printer addresses: `ipp://`, `ipps://`, `socket://` (raw 9100), `lpd://`,
//! `usb://` (docs/DESIGN.md 1).

use crate::error::{Error, Result};
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Scheme {
    Ipp,
    Ipps,
    Socket,
    Lpd,
    Usb,
}

impl Scheme {
    pub fn default_port(self) -> u16 {
        match self {
            Scheme::Ipp | Scheme::Ipps => 631,
            Scheme::Socket => 9100,
            Scheme::Lpd => 515,
            Scheme::Usb => 0,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Scheme::Ipp => "ipp",
            Scheme::Ipps => "ipps",
            Scheme::Socket => "socket",
            Scheme::Lpd => "lpd",
            Scheme::Usb => "usb",
        }
    }
    /// The short badge of the GUI.
    pub fn badge(self) -> &'static str {
        match self {
            Scheme::Ipp => "IPP",
            Scheme::Ipps => "IPPS",
            Scheme::Socket => "RAW",
            Scheme::Lpd => "LPD",
            Scheme::Usb => "USB",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PrinterUri {
    pub scheme: Scheme,
    /// Host name or address (without brackets). For `usb`: the make.
    pub host: String,
    pub port: u16,
    /// IPP: the path (`/ipp/print`); LPD: the queue; USB: the model.
    pub path: String,
    /// USB: `serial` and `path` (a device node) parameters.
    pub serial: Option<String>,
    pub device: Option<String>,
}

/// A queue name for LPD: ASCII letters, digits and `. _ -`, up to 64 bytes.
pub fn valid_queue_name(q: &str) -> bool {
    !q.is_empty() && q.len() <= 64 && q.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Is `s` correctly percent-encoded: every `%` followed by two hex digits,
/// and no escape for a control character (`%0D%0A` has no business in a
/// printer's path; some servers decode it before they act on it).
fn pct_ok(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            if !(b.get(i + 1).is_some_and(u8::is_ascii_hexdigit) && b.get(i + 2).is_some_and(u8::is_ascii_hexdigit)) {
                return false;
            }
            let v = u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap_or(0);
            if v < 0x20 || v == 0x7f {
                return false;
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    true
}

/// The request path of an IPP printer (`/ipp/print`): it goes into
/// `POST {path} HTTP/1.1`, so it is strictly checked. Printable ASCII from
/// the RFC 3986 `path` characters (unreserved, sub-delims, `:` `@` `/`) and
/// well-formed `%XX` escapes only: no control characters, spaces, `?`, `#`,
/// `\`, non-ASCII, `..` segments or doubled slashes; at most 255 bytes.
pub fn valid_ipp_path(p: &str) -> bool {
    if !p.starts_with('/') || p.len() > 255 {
        return false;
    }
    let ok = |b: u8| {
        b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'-' | b'.'
                    | b'_'
                    | b'~'
                    | b'!'
                    | b'$'
                    | b'&'
                    | b'\''
                    | b'('
                    | b')'
                    | b'*'
                    | b'+'
                    | b','
                    | b';'
                    | b'='
                    | b':'
                    | b'@'
                    | b'/'
                    | b'%'
            )
    };
    p.bytes().all(ok) && pct_ok(p) && !p.contains("//") && !p.split('/').any(|seg| seg == ".." || seg == ".")
}

fn pct_decode(s: &str) -> Result<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = s.get(i + 1..i + 3).ok_or_else(|| Error::Usage(format!("bad %-escape in {s:?}")))?;
            out.push(u8::from_str_radix(h, 16).map_err(|_| Error::Usage(format!("bad %-escape in {s:?}")))?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| Error::Usage("the address is not UTF-8".into()))
}

fn pct_encode(s: &str) -> String {
    let mut out = String::new();
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

impl PrinterUri {
    pub fn parse(s: &str) -> Result<PrinterUri> {
        let s = s.trim();
        let (scheme, rest) =
            s.split_once("://").ok_or_else(|| Error::Usage(format!("not a printer address: {s:?}")))?;
        let scheme = match scheme.to_ascii_lowercase().as_str() {
            "ipp" | "http" => Scheme::Ipp,
            "ipps" | "https" => Scheme::Ipps,
            "socket" => Scheme::Socket,
            "lpd" => Scheme::Lpd,
            "usb" => Scheme::Usb,
            o => return Err(Error::Usage(format!("unknown scheme {o:?} (ipp, ipps, socket, lpd, usb)"))),
        };
        if s.len() > 2048 {
            return Err(Error::Usage("address too long".into()));
        }
        if scheme == Scheme::Usb {
            let (main, query) = rest.split_once('?').unwrap_or((rest, ""));
            let (make, model) = main.split_once('/').unwrap_or((main, ""));
            let mut serial = None;
            let mut device = None;
            for kv in query.split('&').filter(|x| !x.is_empty()) {
                let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
                match k {
                    "serial" => serial = Some(pct_decode(v)?),
                    "path" | "device" => device = Some(pct_decode(v)?),
                    _ => {}
                }
            }
            return Ok(PrinterUri {
                scheme,
                host: pct_decode(make)?,
                port: 0,
                path: pct_decode(model)?,
                serial,
                device,
            });
        }
        let (auth, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, ""),
        };
        if auth.contains('@') {
            return Err(Error::Usage("credentials in an address are not accepted (use --password-file)".into()));
        }
        let (host, port) = if let Some(r) = auth.strip_prefix('[') {
            let (h, p) = r.split_once(']').ok_or_else(|| Error::Usage("bad IPv6 address".into()))?;
            (h.to_string(), p.strip_prefix(':').map(str::to_string))
        } else if let Some((h, p)) = auth.rsplit_once(':') {
            (h.to_string(), Some(p.to_string()))
        } else {
            (auth.to_string(), None)
        };
        // a host name or address: ASCII letters, digits, `. - _`, `:` (IPv6) and `%` (zone)
        if host.is_empty()
            || host.len() > 253
            || !host.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b':' | b'%'))
        {
            return Err(Error::Usage(format!("bad host in {s:?}")));
        }
        let port = match port {
            Some(p) if !p.is_empty() => p.parse::<u16>().map_err(|_| Error::Usage(format!("bad port in {s:?}")))?,
            _ => scheme.default_port(),
        };
        let mut path = path.to_string();
        if matches!(scheme, Scheme::Ipp | Scheme::Ipps) {
            if path.is_empty() {
                path = "/ipp/print".to_string();
            }
            if !valid_ipp_path(&path) {
                return Err(Error::Usage(format!(
                    "bad path in {s:?} (printable ASCII only, no spaces, ? or #, well-formed %XX escapes)"
                )));
            }
        }
        if scheme == Scheme::Lpd {
            path = path.trim_start_matches('/').to_string();
            if !valid_queue_name(&path) {
                return Err(Error::Usage(format!("bad LPD queue name in {s:?} (letters, digits and . _ - only)")));
            }
        }
        if scheme == Scheme::Socket {
            path.clear();
        }
        Ok(PrinterUri { scheme, host, port, path, serial: None, device: None })
    }

    /// `host:port` for connecting and for the pin store.
    pub fn authority(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    pub fn is_ip_network(&self) -> bool {
        self.scheme != Scheme::Usb
    }
}

impl fmt::Display for PrinterUri {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.scheme {
            Scheme::Usb => {
                write!(f, "usb://{}/{}", pct_encode(&self.host), pct_encode(&self.path))?;
                let mut sep = '?';
                if let Some(s) = &self.serial {
                    write!(f, "{sep}serial={}", pct_encode(s))?;
                    sep = '&';
                }
                if let Some(d) = &self.device {
                    write!(f, "{sep}path={}", pct_encode(d))?;
                }
                Ok(())
            }
            s => {
                let host = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
                let port = if self.port == s.default_port() { String::new() } else { format!(":{}", self.port) };
                let path = match s {
                    Scheme::Lpd => format!("/{}", self.path),
                    Scheme::Socket => String::new(),
                    _ => self.path.clone(),
                };
                write!(f, "{}://{host}{port}{path}", s.name())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_print() {
        let u = PrinterUri::parse("ipps://printer.local/ipp/print").unwrap();
        assert_eq!((u.scheme, u.port, u.path.as_str()), (Scheme::Ipps, 631, "/ipp/print"));
        assert_eq!(u.to_string(), "ipps://printer.local/ipp/print");
        let u = PrinterUri::parse("socket://10.0.0.5").unwrap();
        assert_eq!(u.port, 9100);
        assert_eq!(u.to_string(), "socket://10.0.0.5");
        let u = PrinterUri::parse("lpd://10.0.0.5/raw").unwrap();
        assert_eq!(u.path, "raw");
        assert_eq!(u.to_string(), "lpd://10.0.0.5/raw");
        let u = PrinterUri::parse("ipp://[fe80::1]:8631/x").unwrap();
        assert_eq!((u.host.as_str(), u.port), ("fe80::1", 8631));
        assert_eq!(u.to_string(), "ipp://[fe80::1]:8631/x");
        let u = PrinterUri::parse("ipp://host").unwrap();
        assert_eq!(u.path, "/ipp/print");
    }

    #[test]
    fn usb() {
        let u = PrinterUri::parse("usb://HP/LaserJet%20P1102?serial=ABC123").unwrap();
        assert_eq!((u.host.as_str(), u.path.as_str(), u.serial.as_deref()), ("HP", "LaserJet P1102", Some("ABC123")));
        assert_eq!(u.to_string(), "usb://HP/LaserJet%20P1102?serial=ABC123");
    }

    #[test]
    fn rejects() {
        assert!(PrinterUri::parse("ftp://x").is_err());
        assert!(PrinterUri::parse("ipp://user:pw@host/").is_err());
        assert!(PrinterUri::parse("ipp://host:99999/").is_err());
        assert!(PrinterUri::parse("hostonly").is_err());
        assert!(PrinterUri::parse("ipp:///x").is_err());
    }

    #[test]
    fn paths_and_queues_are_strict() {
        for bad in [
            "ipp://h/ipp/print\r\nX-Evil: 1",
            "ipp://h/a%0d%0ab%",
            "ipp://h/a b",
            "ipp://h/a?b=1",
            "ipp://h/a#f",
            "ipp://h/../x",
            "ipp://h//x",
            "ipp://h/\u{e9}",
            "ipp://h/a\\b",
            "ipp://h/%zz",
            "lpd://h/q\n\x05x",
            "lpd://h/",
            "lpd://h/a b",
            "ipp://h\r\nx/",
            "ipp://h<x>/",
        ] {
            assert!(PrinterUri::parse(bad).is_err(), "{bad:?}");
        }
        assert_eq!(PrinterUri::parse("ipp://h/ipp/print%20x").unwrap().path, "/ipp/print%20x");
        assert!(PrinterUri::parse("ipps://h.local:443/printers/Office_1").is_ok());
        assert!(PrinterUri::parse("lpd://h/raw-1.x").is_ok());
        assert!(valid_ipp_path("/ipp/print") && valid_ipp_path("/printers/a+b") && !valid_ipp_path("ipp/print"));
    }
}
