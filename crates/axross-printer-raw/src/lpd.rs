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
    if uri.path.is_empty() || uri.path.len() > 64 || uri.path.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(Error::Usage("an LPD queue name is needed: lpd://host/queue".into()));
    }
    match attempt(uri, data, job_name, user, deadline, cancel, false) {
        Err(Error::Unreachable(m))
            if !cancel.is_cancelled()
                && (m.contains("reset") || m.contains("closed") || m.contains("Broken") || m.contains("eof")) =>
        {
            log::info!("LPD printer closed the first try ({m}); trying a reserved source port");
            attempt(uri, data, job_name, user, deadline, cancel, true)
        }
        r => r,
    }
}

fn attempt(
    uri: &PrinterUri,
    data: &[u8],
    job_name: &str,
    user: &str,
    deadline: Deadline,
    cancel: &CancelToken,
    privileged: bool,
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
    let ctl = control_file(&host, &clean(user, 31), &clean(job_name, 99), &df);
    s.write_all(format!("\x02{} {cf}\n", ctl.len()).as_bytes()).map_err(io)?;
    ack(&mut s, "the control file header")?;
    s.write_all(ctl.as_bytes()).map_err(io)?;
    s.write_all(&[0]).map_err(io)?;
    ack(&mut s, "the control file")?;
    s.write_all(format!("\x03{} {df}\n", data.len()).as_bytes()).map_err(io)?;
    ack(&mut s, "the data file header")?;
    s.write_all(data).map_err(io)?;
    s.write_all(&[0]).map_err(io)?;
    ack(&mut s, "the data file")?;
    Ok(())
}

/// Short queue state (`\x03`), read-only. The answer is plain text, capped.
pub fn queue_status(uri: &PrinterUri, deadline: Deadline, cancel: &CancelToken) -> Result<String> {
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
    fn control_file_shape() {
        let c = control_file("host", "me", "doc", "dfA123host");
        assert_eq!(c, "Hhost\nPme\nJdoc\nNdoc\nldfA123host\nUdfA123host\n");
    }
}
