//! Connecting with hard time limits. DNS runs on a helper thread (the system
//! resolver cannot be interrupted), connects have a timeout, and every read
//! and write loops in short slices so a deadline or a cancel is honoured
//! within a second even against a printer that accepts and then stalls.

use crate::{CancelToken, Deadline, Error, Result};
use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::mpsc;
use std::time::Duration;

/// Resolve `host` without blocking longer than the deadline.
pub fn resolve(host: &str, port: u16, deadline: Deadline, cancel: &CancelToken) -> Result<Vec<SocketAddr>> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(vec![SocketAddr::new(ip, port)]);
    }
    let (tx, rx) = mpsc::channel();
    let h = host.to_string();
    std::thread::Builder::new()
        .name("resolve".into())
        .spawn(move || {
            let r = (h.as_str(), port).to_socket_addrs().map(|i| i.collect::<Vec<_>>());
            let _ = tx.send(r);
        })
        .map_err(|e| Error::Local(e.to_string()))?;
    loop {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        if deadline.expired() {
            return Err(Error::Timeout(t!("err.net.lookup", host = host)));
        }
        match rx.recv_timeout(deadline.slice(Duration::from_millis(200))) {
            Ok(Ok(v)) if !v.is_empty() => return Ok(v),
            Ok(Ok(_)) => return Err(Error::Unreachable(t!("err.net.no_address_for", host = host))),
            Ok(Err(e)) => return Err(Error::Unreachable(format!("{host}: {e}"))),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(Error::Unreachable(t!("err.net.lookup_failed", host = host)));
            }
        }
    }
}

/// Connect to the first reachable address (IPv4 first: printers mostly are).
pub fn connect(host: &str, port: u16, deadline: Deadline, cancel: &CancelToken) -> Result<TcpStream> {
    let mut addrs = resolve(host, port, deadline, cancel)?;
    addrs.sort_by_key(|a| a.is_ipv6());
    addrs.truncate(4);
    let mut last = None;
    let per = Duration::from_secs(5);
    for a in addrs {
        // connect in slices of 250 ms so a cancel is seen
        let end = deadline.remaining().min(per);
        let t0 = std::time::Instant::now();
        loop {
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            if deadline.expired() {
                return Err(Error::Timeout(t!("err.net.connecting", host = host, port = port)));
            }
            let left = end.saturating_sub(t0.elapsed());
            if left.is_zero() {
                last = Some(io::Error::new(io::ErrorKind::TimedOut, t!("err.net.connect_timeout")));
                break;
            }
            // (a std connect_timeout cannot be cancelled early: slices keep it short)
            match TcpStream::connect_timeout(&a, left.min(Duration::from_millis(250))) {
                Ok(s) => {
                    let _ = s.set_nodelay(true);
                    return Ok(s);
                }
                Err(e) if e.kind() == io::ErrorKind::TimedOut || e.kind() == io::ErrorKind::WouldBlock => continue,
                Err(e) => {
                    last = Some(e);
                    break;
                }
            }
        }
    }
    let e = last.map(|e| e.to_string()).unwrap_or_else(|| t!("err.net.no_address"));
    Err(Error::Unreachable(format!("{host}:{port}: {e}")))
}

/// A TCP stream whose reads and writes honour a deadline and a cancel token.
pub struct TimedStream {
    pub sock: TcpStream,
    pub deadline: Deadline,
    pub cancel: CancelToken,
    /// Longest silence tolerated on one read (None: only the deadline).
    pub idle: Option<Duration>,
}

impl TimedStream {
    pub fn new(sock: TcpStream, deadline: Deadline, cancel: CancelToken) -> Self {
        TimedStream { sock, deadline, cancel, idle: None }
    }

    fn check(&self) -> io::Result<()> {
        if self.cancel.is_cancelled() {
            // (not ErrorKind::Interrupted: write_all and read_exact retry on that)
            return Err(io::Error::other(CancelledIo));
        }
        if self.deadline.expired() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, t!("err.net.budget")));
        }
        Ok(())
    }
}

fn is_timeout(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut)
}

/// The result of setting a socket's timeout. macOS answers "invalid argument" once the other side
/// has closed the connection, although what it sent is still there to be read: a printer that
/// answers and hangs up at once would count as unreachable, its answer unread. The read or write
/// that follows cannot block then (it returns the rest, the end, or the real error).
fn timeout_set(r: io::Result<()>) -> io::Result<()> {
    timeout_set_on(cfg!(target_vendor = "apple"), r)
}

fn timeout_set_on(apple: bool, r: io::Result<()>) -> io::Result<()> {
    match r {
        Err(e) if apple && e.kind() == io::ErrorKind::InvalidInput => Ok(()),
        r => r,
    }
}

impl Read for TimedStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let start = std::time::Instant::now();
        loop {
            self.check()?;
            timeout_set(self.sock.set_read_timeout(Some(self.deadline.slice(Duration::from_millis(250)))))?;
            match self.sock.read(buf) {
                Err(e) if is_timeout(&e) => {
                    if self.idle.is_some_and(|i| start.elapsed() >= i) {
                        return Err(io::Error::new(io::ErrorKind::TimedOut, t!("err.net.no_data")));
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                r => return r,
            }
        }
    }
}

impl Write for TimedStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let start = std::time::Instant::now();
        loop {
            self.check()?;
            timeout_set(self.sock.set_write_timeout(Some(self.deadline.slice(Duration::from_millis(250)))))?;
            match self.sock.write(buf) {
                Err(e) if is_timeout(&e) => {
                    if self.idle.is_some_and(|i| start.elapsed() >= i) {
                        return Err(io::Error::new(io::ErrorKind::TimedOut, t!("err.net.no_more")));
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                r => return r,
            }
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        self.sock.flush()
    }
}

/// The marker inside the io error of a cancelled stream.
#[derive(Debug)]
pub struct CancelledIo;

impl std::fmt::Display for CancelledIo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&t!("err.cancelled"))
    }
}

impl std::error::Error for CancelledIo {}

pub fn is_cancel(e: &io::Error) -> bool {
    e.get_ref().is_some_and(|i| i.is::<CancelledIo>())
}

/// io errors from a [`TimedStream`] back to ours.
pub fn map_io(e: io::Error, what: impl AsRef<str>) -> Error {
    let what = what.as_ref();
    if is_cancel(&e) {
        return Error::Cancelled;
    }
    match e.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => Error::Timeout(what.to_string()),
        _ => Error::Unreachable(format!("{what}: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_closed_connection_on_macos_is_still_read() {
        if cfg!(unix) {
            let einval = || Err(io::Error::from_raw_os_error(22));
            assert!(timeout_set_on(true, einval()).is_ok());
            assert!(timeout_set_on(false, einval()).is_err(), "only there");
        }
        let other = || Err(io::Error::new(io::ErrorKind::NotConnected, "gone"));
        assert!(timeout_set_on(true, other()).is_err(), "only this error");
        assert!(timeout_set_on(true, Ok(())).is_ok());
    }
}
