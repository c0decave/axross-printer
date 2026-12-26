//! The opt-in subnet probe: connect to 631, 9100 and 515 of each host of a
//! private subnet with a short timeout, a small thread pool and a hard cap.
//! Never automatic; never outside private address space.

use axross_printer_core::{CancelToken, Deadline, Error, Result};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Open {
    pub ip: Ipv4Addr,
    pub ipp: bool,
    pub raw: bool,
    pub lpd: bool,
}

/// `192.168.1.0/24` to its hosts. At most /22 (1022 hosts); private ranges only.
pub fn hosts(cidr: &str) -> Result<Vec<Ipv4Addr>> {
    let (ip, bits) = cidr.split_once('/').ok_or_else(|| Error::Usage("a subnet like 192.168.1.0/24".into()))?;
    let ip: Ipv4Addr = ip.parse().map_err(|_| Error::Usage("an IPv4 subnet like 192.168.1.0/24".into()))?;
    let bits: u32 = bits.parse().map_err(|_| Error::Usage("bad prefix length".into()))?;
    if !(22..=30).contains(&bits) {
        return Err(Error::Usage("the probe covers /22 to /30".into()));
    }
    if !(ip.is_private() || ip.is_link_local()) {
        return Err(Error::Usage(
            "the probe stays in private address space (10/8, 172.16/12, 192.168/16, 169.254/16)".into(),
        ));
    }
    let mask = u32::MAX << (32 - bits);
    let base = u32::from(ip) & mask;
    let n = 1u32 << (32 - bits);
    Ok((1..n - 1).map(|i| Ipv4Addr::from(base + i)).collect())
}

pub fn probe(cidr: &str, cancel: &CancelToken, budget: Duration, mut on_found: impl FnMut(&Open)) -> Result<Vec<Open>> {
    let list = Arc::new(hosts(cidr)?);
    let next = Arc::new(AtomicUsize::new(0));
    let found: Arc<Mutex<Vec<Open>>> = Arc::new(Mutex::new(Vec::new()));
    let deadline = Deadline::after(budget);
    let mut handles = Vec::new();
    for _ in 0..32 {
        let (list, next, found, cancel) = (list.clone(), next.clone(), found.clone(), cancel.clone());
        handles.push(std::thread::spawn(move || {
            loop {
                if cancel.is_cancelled() || deadline.expired() {
                    return;
                }
                let i = next.fetch_add(1, Ordering::SeqCst);
                let Some(ip) = list.get(i).copied() else { return };
                let try_port = |p: u16| {
                    TcpStream::connect_timeout(&SocketAddr::new(IpAddr::V4(ip), p), Duration::from_millis(300)).is_ok()
                };
                let o = Open { ip, ipp: try_port(631), raw: try_port(9100), lpd: try_port(515) };
                if o.ipp || o.raw || o.lpd {
                    found.lock().unwrap_or_else(|e| e.into_inner()).push(o);
                }
            }
        }));
    }
    // report as they come
    let mut reported = 0;
    loop {
        let done = handles.iter().all(|h| h.is_finished());
        let snapshot = found.lock().unwrap_or_else(|e| e.into_inner()).clone();
        for o in &snapshot[reported..] {
            on_found(o);
        }
        reported = snapshot.len();
        if done {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    for h in handles {
        let _ = h.join();
    }
    let mut v = found.lock().unwrap_or_else(|e| e.into_inner()).clone();
    v.sort_by_key(|o| o.ip);
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_lists() {
        let h = hosts("192.168.1.0/24").unwrap();
        assert_eq!(
            (h.len(), h[0], *h.last().unwrap()),
            (254, Ipv4Addr::new(192, 168, 1, 1), Ipv4Addr::new(192, 168, 1, 254))
        );
        assert_eq!(hosts("10.0.0.0/22").unwrap().len(), 1022);
        assert!(hosts("10.0.0.0/16").is_err());
        assert!(hosts("8.8.8.0/24").is_err());
        assert!(hosts("nonsense").is_err());
    }
}
