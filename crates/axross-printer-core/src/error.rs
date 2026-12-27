//! Errors, with the exit codes the CLI maps them to (docs/DESIGN.md 6.1).

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// A wrong command line or argument (exit 2).
    Usage(String),
    /// The printer cannot be reached: connect, DNS, timeout (exit 3).
    Unreachable(String),
    /// The printer answered and refused (exit 4); `status` is the IPP status
    /// name or an LPD/HTTP code.
    Rejected { status: String, message: String },
    /// The TLS certificate is unknown or changed (exit 5).
    Trust(TrustError),
    /// The document could not be converted for this printer (exit 6).
    Conversion(String),
    /// The printer speaks nothing we can produce, or the language is unknown.
    Unsupported(String),
    /// A hard time budget ran out.
    Timeout(String),
    /// The caller cancelled.
    Cancelled,
    /// Bad data from the other side (a parser limit or a malformed answer).
    Protocol(String),
    /// Local file or configuration problem.
    Local(String),
    /// The passthrough scanner stopped a ready-made file (exit 6).
    Refused(Refusal),
}

/// Why a file that is sent to the printer as it is was stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub kind: RefusalKind,
    /// The first findings, each with its byte offset.
    pub reasons: Vec<String>,
    /// How many more findings there were.
    pub more: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefusalKind {
    /// Named printer-control operations (PJL file system, system parameters,
    /// the printer's disk): only the CLI's `--allow-printer-control` lifts it.
    Control,
    /// PostScript that can run code the scanner cannot see: the user may
    /// agree for this one job (CLI `--allow-dynamic-ps`, GUI dialog).
    DynamicCode,
}

/// What the TLS pin check found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustError {
    /// First contact: the certificate is not pinned yet.
    Unknown(Box<CertInfo>),
    /// The pinned certificate changed: a hard error.
    Changed { old_sha256: String, new: Box<CertInfo> },
}

/// What the dialog and the CLI prompt show about a certificate.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CertInfo {
    /// `host:port` it was seen on.
    pub host: String,
    /// SHA-256 of the DER leaf certificate, lowercase hex, 64 digits.
    pub sha256: String,
    pub subject: String,
    pub issuer: String,
    pub not_before: String,
    pub not_after: String,
    pub self_signed: bool,
}

impl CertInfo {
    /// `SHA256:AB:CD:...` as printers and browsers show it.
    pub fn fingerprint_display(&self) -> String {
        fingerprint_display(&self.sha256)
    }
}

pub fn fingerprint_display(hex: &str) -> String {
    let mut out = String::from("SHA256:");
    for (i, c) in hex.as_bytes().chunks(2).enumerate() {
        if i > 0 {
            out.push(':');
        }
        out.push_str(&String::from_utf8_lossy(c).to_uppercase());
    }
    out
}

/// `SHA256:AB:CD..` or plain hex -> 64 lowercase hex digits.
pub fn parse_fingerprint(s: &str) -> Option<String> {
    let s = s.trim();
    let s = s.strip_prefix("SHA256:").or_else(|| s.strip_prefix("sha256:")).unwrap_or(s);
    let hex: String = s.chars().filter(|c| *c != ':').collect::<String>().to_lowercase();
    (hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then_some(hex)
}

impl Error {
    pub fn exit_code(&self) -> i32 {
        match self {
            Error::Usage(_) => 2,
            Error::Unreachable(_) | Error::Timeout(_) => 3,
            Error::Rejected { .. } => 4,
            Error::Trust(_) => 5,
            Error::Conversion(_) | Error::Unsupported(_) => 6,
            Error::Cancelled => 130,
            Error::Protocol(_) => 3,
            Error::Local(_) => 1,
            Error::Refused(_) => 6,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Usage(m) => write!(f, "{m}"),
            Error::Unreachable(m) => write!(f, "{}", t!("err.unreachable", detail = m.as_str())),
            Error::Rejected { status, message } if message.is_empty() => {
                write!(f, "{}", t!("err.rejected", status = status.as_str()))
            }
            Error::Rejected { status, message } => {
                write!(f, "{}", t!("err.rejected_msg", status = status.as_str(), message = message.as_str()))
            }
            Error::Trust(TrustError::Unknown(c)) => {
                write!(f, "{}", t!("err.trust.unknown", host = c.host.as_str(), fingerprint = c.fingerprint_display()))
            }
            Error::Trust(TrustError::Changed { old_sha256, new }) => write!(
                f,
                "{}",
                t!(
                    "err.trust.changed",
                    host = new.host.as_str(),
                    old = fingerprint_display(old_sha256),
                    new = new.fingerprint_display()
                )
            ),
            Error::Conversion(m) => write!(f, "{}", t!("err.conversion", detail = m.as_str())),
            Error::Unsupported(m) => write!(f, "{m}"),
            Error::Timeout(m) => write!(f, "{}", t!("err.timeout", detail = m.as_str())),
            Error::Cancelled => write!(f, "{}", t!("err.cancelled")),
            Error::Protocol(m) => write!(f, "{}", t!("err.protocol", detail = m.as_str())),
            Error::Local(m) => write!(f, "{m}"),
            Error::Refused(r) => write!(f, "{r}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        use std::io::ErrorKind::*;
        match e.kind() {
            TimedOut | WouldBlock => Error::Timeout(e.to_string()),
            ConnectionRefused | ConnectionReset | ConnectionAborted | NotConnected | AddrNotAvailable | BrokenPipe
            | UnexpectedEof => Error::Unreachable(e.to_string()),
            _ => Error::Local(e.to_string()),
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            RefusalKind::Control => write!(f, "{}", t!("err.refusal.control"))?,
            RefusalKind::DynamicCode => write!(f, "{}", t!("err.refusal.dynamic"))?,
        }
        write!(f, " ({}", self.reasons.join("; "))?;
        if self.more > 0 {
            write!(f, "; {}", t!("err.refusal.more", n = self.more))?;
        }
        write!(f, ")")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_round_trip() {
        let hex = "ab".repeat(32);
        let d = fingerprint_display(&hex);
        assert!(d.starts_with("SHA256:AB:AB"));
        assert_eq!(parse_fingerprint(&d).as_deref(), Some(hex.as_str()));
        assert_eq!(parse_fingerprint(&hex).as_deref(), Some(hex.as_str()));
        assert!(parse_fingerprint("SHA256:zz").is_none());
    }

    #[test]
    fn exit_codes() {
        assert_eq!(Error::Usage("x".into()).exit_code(), 2);
        assert_eq!(Error::Unreachable("x".into()).exit_code(), 3);
        assert_eq!(Error::Rejected { status: "x".into(), message: String::new() }.exit_code(), 4);
        assert_eq!(Error::Conversion("x".into()).exit_code(), 6);
    }
}
