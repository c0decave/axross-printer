//! Raw port 9100: connect, send, wait for the printer to take everything,
//! and read-only PJL queries. The close is graceful (FIN, then wait for the
//! peer) so tail data is not lost.

use crate::pjl::{self, Query, Reply};
use axross_printer_core::net::{self, TimedStream};
use axross_printer_core::{CancelToken, Deadline, Error, PrinterUri, Result};
use std::io::{Read, Write};
use std::net::Shutdown;
use std::time::Duration;

/// Send `data` to a raw port. `idle`: how long the printer may refuse to
/// take bytes before the job is given up (a printer out of paper keeps the
/// TCP window closed).
pub fn send_raw(
    uri: &PrinterUri,
    mut data: impl Read,
    deadline: Deadline,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(u64),
) -> Result<u64> {
    let sock = net::connect(&uri.host, uri.port, deadline, cancel)?;
    let mut s = TimedStream::new(sock, deadline, cancel.clone());
    s.idle = Some(Duration::from_secs(90));
    let mut buf = vec![0u8; 16 * 1024];
    let mut total = 0u64;
    loop {
        let n = data.read(&mut buf).map_err(Error::from)?;
        if n == 0 {
            break;
        }
        s.write_all(&buf[..n]).map_err(|e| net::map_io(e, "sending to the printer"))?;
        total += n as u64;
        progress(total);
    }
    s.flush().map_err(Error::from)?;
    // graceful close: FIN, then give the printer a little time to close too
    let _ = s.sock.shutdown(Shutdown::Write);
    s.deadline = Deadline::after(deadline.remaining().min(Duration::from_secs(5)));
    s.idle = Some(Duration::from_secs(3));
    let mut sink = [0u8; 256];
    loop {
        match s.read(&mut sink) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
    }
    Ok(total)
}

/// Send one read-only PJL query and read the answer. `Ok(None)`: the
/// printer did not answer (no PJL, or no back channel): that is "unknown",
/// not an error.
pub fn pjl_query(uri: &PrinterUri, q: Query, wait: Duration, cancel: &CancelToken) -> Result<Option<Reply>> {
    let deadline = Deadline::after(wait + Duration::from_secs(2));
    let sock = net::connect(&uri.host, uri.port, deadline, cancel)?;
    let mut s = TimedStream::new(sock, Deadline::after(wait), cancel.clone());
    s.write_all(&q.request()).map_err(|e| net::map_io(e, "querying the printer"))?;
    let mut got = Vec::new();
    let mut buf = [0u8; 1024];
    loop {
        match s.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                got.extend_from_slice(&buf[..n]);
                if let Some(r) = pjl::parse_reply(&got) {
                    return Ok(Some(r));
                }
                if got.len() > pjl::MAX_REPLY {
                    break;
                }
            }
            Err(e) if net::is_cancel(&e) => return Err(Error::Cancelled),
            Err(_) => break,
        }
    }
    Ok(None)
}
