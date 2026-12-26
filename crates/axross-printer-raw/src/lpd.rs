//! LPD, RFC 1179: receive-a-printer-job with a control file and one raw data
//! file (`l`: print as is, never `f`). The connection starts from an
//! ephemeral port; a printer that insists on the source ports 721-731 gets a
//! second try from there when this process may bind them (never asks for
//! root; the error says which).

use axross_printer_core::net::{self, TimedStream};
use axross_printer_core::{CancelToken, Deadline, Error, PrinterUri, Result};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

fn host_label() -> String {
    let h = std::env::var("HOSTNAME").or_else(|_| std::env::var("COMPUTERNAME")).unwrap_or_else(|_| "localhost".into());
    let s: String = h.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(31).collect();
    if s.is_empty() { "localhost".into() } else { s }
}

fn clean(s: &str, n: usize) -> String {
    s.chars().map(|c| if c.is_ascii_graphic() || c == ' ' { c } else { '_' }).take(n).collect()
}

/// The control file of a job (`H`ost, `P`erson, `J`ob name, `N`ame, `l` the
/// data file, `U`nlink it afterwards).
pub fn control_file(host: &str, user: &str, job: &str, data_name: &str) -> String {
    format!("H{host}\nP{user}\nJ{job}\nN{job}\nl{data_name}\nU{data_name}\n")
}

fn ack(s: &mut TimedStream, what: &str) -> Result<()> {
    let mut b = [0u8; 1];
    s.read_exact(&mut b).map_err(|e| net::map_io(e, &format!("waiting for the printer's answer to {what}")))?;
    if b[0] != 0 {
        return Err(Error::Rejected {
            status: format!("lpd-nack-{}", b[0]),
            message: format!("the printer refused {what} (wrong queue name?)"),
        });
    }
    Ok(())
}

fn connect_privileged(uri: &PrinterUri, deadline: Deadline, cancel: &CancelToken) -> Result<TcpStream> {
    let addrs = net::resolve(&uri.host, uri.port, deadline, cancel)?;
    let addr: SocketAddr =
        *addrs.iter().find(|a| a.is_ipv4()).or(addrs.first()).ok_or_else(|| Error::Unreachable("no address".into()))?;
    let mut denied = false;
    for port in (721..=731).rev() {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        if deadline.expired() {
            return Err(Error::Timeout("connecting from a reserved source port".into()));
        }
        let domain = if addr.is_ipv4() { socket2::Domain::IPV4 } else { socket2::Domain::IPV6 };
        let sock = socket2::Socket::new(domain, socket2::Type::STREAM, None).map_err(Error::from)?;
        let local: SocketAddr =
            if addr.is_ipv4() { ([0, 0, 0, 0], port).into() } else { (std::net::Ipv6Addr::UNSPECIFIED, port).into() };
        match sock.bind(&local.into()) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                denied = true;
                break;
            }
            Err(_) => continue,
        }
        if sock.connect_timeout(&addr.into(), deadline.slice(Duration::from_secs(3))).is_ok() {
            return Ok(sock.into());
        }
    }
    if denied {
        Err(Error::Unreachable(
            "the printer wants a source port 721-731 (RFC 1179), which needs root or CAP_NET_BIND_SERVICE here".into(),
        ))
    } else {
        Err(Error::Unreachable("no source port 721-731 was free".into()))
    }
}

/// Send one job. `data` is the whole job (the real size goes into the
/// protocol, never "size 0").
pub fn send_lpd(
    uri: &PrinterUri,
    data: &[u8],
    job_name: &str,
    user: &str,
    deadline: Deadline,
    cancel: &CancelToken,
) -> Result<()> {
    check_queue(uri)?;
    let mut phase = Phase::Connect;
    match attempt(uri, data, job_name, user, deadline, cancel, false, &mut phase) {
        Err(e) if may_retry(phase, &e, cancel) => {
            log::info!("LPD printer closed the first try ({e}); trying a reserved source port");
            let mut phase2 = Phase::Connect;
            attempt(uri, data, job_name, user, deadline, cancel, true, &mut phase2)
        }
        r => r,
    }
}

/// How far a try got. The retry from a reserved source port is only allowed
/// before the data file was announced.
///
/// Why that is safe: in RFC 1179 a job exists for the printer once its data
/// file has been received completely (a control file alone prints nothing and
/// is dropped by every daemon when the connection ends). Up to the moment we
/// send the data file's subcommand (`\x03 count name`) the printer has
/// received at most the queue name and a control file, so a second try cannot
/// print a second copy. From the data file header on, a failure may have come
/// after the printer took the whole file (a lost last ack), and the user has
/// to decide to send again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Connect,
    Control,
    Data,
}

/// The retry policy: only a closed or reset connection, only before the data
/// file, never after a cancel or a refusal (a nack means the queue name is
/// wrong: another source port will not change it).
pub fn may_retry(phase: Phase, e: &Error, cancel: &CancelToken) -> bool {
    phase != Phase::Data && !cancel.is_cancelled() && matches!(e, Error::Unreachable(_))
}

/// An LPD queue name: printable ASCII without spaces, slashes or control
/// characters, at most 64 bytes (RFC 1179 allows no more in a command line
/// than a name without whitespace).
pub fn valid_queue(q: &str) -> bool {
    axross_printer_core::uri::valid_queue_name(q)
}

fn check_queue(uri: &PrinterUri) -> Result<()> {
    if !valid_queue(&uri.path) {
        return Err(Error::Usage(
            "an LPD queue name is needed: lpd://host/queue (letters, digits and . _ - only)".into(),
        ));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn attempt(
    uri: &PrinterUri,
    data: &[u8],
    job_name: &str,
    user: &str,
    deadline: Deadline,
    cancel: &CancelToken,
    privileged: bool,
    phase: &mut Phase,
) -> Result<()> {
    let sock = if privileged {
        connect_privileged(uri, deadline, cancel)?
    } else {
        net::connect(&uri.host, uri.port, deadline, cancel)?
    };
    let mut s = TimedStream::new(sock, deadline, cancel.clone());
    s.idle = Some(Duration::from_secs(60));
    let host = host_label();
    let num = (std::process::id() % 1000) as u32;
    let (cf, df) = (format!("cfA{num:03}{host}"), format!("dfA{num:03}{host}"));
    let io = |e: std::io::Error| net::map_io(e, "sending to the printer");
    s.write_all(format!("\x02{}\n", uri.path).as_bytes()).map_err(io)?;
    ack(&mut s, "the queue")?;
    *phase = Phase::Control;
    let ctl = control_file(&host, &clean(user, 31), &clean(job_name, 99), &df);
    s.write_all(format!("\x02{} {cf}\n", ctl.len()).as_bytes()).map_err(io)?;
    ack(&mut s, "the control file header")?;
    s.write_all(ctl.as_bytes()).map_err(io)?;
    s.write_all(&[0]).map_err(io)?;
    ack(&mut s, "the control file")?;
    *phase = Phase::Data;
    s.write_all(format!("\x03{} {df}\n", data.len()).as_bytes()).map_err(io)?;
    ack(&mut s, "the data file header")?;
    s.write_all(data).map_err(io)?;
    s.write_all(&[0]).map_err(io)?;
    ack(&mut s, "the data file")?;
    Ok(())
}

/// Short queue state (`\x03`), read-only. The answer is plain text, capped.
pub fn queue_status(uri: &PrinterUri, deadline: Deadline, cancel: &CancelToken) -> Result<String> {
    check_queue(uri)?;
    let sock = net::connect(&uri.host, uri.port, deadline, cancel)?;
    let mut s = TimedStream::new(sock, deadline, cancel.clone());
    s.idle = Some(Duration::from_secs(5));
    s.write_all(format!("\x03{}\n", uri.path).as_bytes()).map_err(|e| net::map_io(e, "asking for the queue"))?;
    let mut out = Vec::new();
    (&mut s).take(16 * 1024).read_to_end(&mut out).ok();
    Ok(axross_printer_core::text::sanitize(&String::from_utf8_lossy(&out), 4000))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_policy() {
        let c = CancelToken::new();
        let closed = Error::Unreachable("connection closed".into());
        assert!(may_retry(Phase::Connect, &closed, &c));
        assert!(may_retry(Phase::Control, &closed, &c));
        // the data file was announced: the printer may have the whole job
        assert!(!may_retry(Phase::Data, &closed, &c));
        assert!(!may_retry(Phase::Data, &Error::Unreachable("reset".into()), &c));
        let nack = Error::Rejected { status: "lpd-nack-1".into(), message: "x".into() };
        assert!(!may_retry(Phase::Connect, &nack, &c));
        let cancelled = CancelToken::new();
        cancelled.cancel();
        assert!(!may_retry(Phase::Connect, &closed, &cancelled));
    }

    #[test]
    fn queue_names() {
        assert!(valid_queue("raw") && valid_queue("lp0") && valid_queue("PASSTHRU.1"));
        for bad in ["", "a b", "a\nb", "a\x05b", "../x", "q/x", "é", &"x".repeat(65)] {
            assert!(!valid_queue(bad), "{bad:?}");
        }
    }

    #[test]
    fn control_file_shape() {
        let c = control_file("host", "me", "doc", "dfA123host");
        assert_eq!(c, "Hhost\nPme\nJdoc\nNdoc\nldfA123host\nUdfA123host\n");
    }
}
