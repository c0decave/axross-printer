//! axross-printer USB: find USB printers and send them a job, without the
//! system print queue.
//!
//! - Linux: `/dev/usb/lp*` (the `usblp` driver; identity from sysfs) or
//!   `nusb` with the kernel driver detached.
//! - Windows: the `usbprint` device interface (`GUID_DEVINTERFACE_USBPRINT`),
//!   opened like a file. UNVERIFIED on hardware.
//! - macOS: `nusb` (IOKit). UNVERIFIED on hardware.
//!
//! A device write can block for ever on a stuck printer and cannot be
//! interrupted, so it runs on its own thread and the caller waits with a
//! deadline and a cancel token ([`send`]).
#![deny(unsafe_op_in_unsafe_fn)]

#[macro_use]
extern crate axross_printer_core;

pub mod deviceid;
pub mod lp;
pub mod nusb_backend;
#[cfg(windows)]
pub mod windows;

use axross_printer_core::{CancelToken, Deadline, Error, Language, PrinterUri, Result, Scheme};
use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

pub use deviceid::DeviceId;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Backend {
    /// `/dev/usb/lpN` (Linux) or a `usbprint` device path (Windows).
    DevicePath(String),
    /// Opened through nusb: vendor, product, bus id and device address.
    Nusb { vid: u16, pid: u16, bus: String, addr: u8, interface: u8 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsbPrinter {
    pub make: String,
    pub model: String,
    pub serial: String,
    /// The raw IEEE 1284 Device ID.
    pub device_id: String,
    /// Languages from the Device ID's `CMD:` field.
    pub languages: Vec<Language>,
    pub backend: Backend,
    /// Where the printer is plugged in: the bus and port path (`1-2.3`, as in
    /// sysfs). It tells two identical printers apart; empty when unknown.
    pub port: String,
}

impl UsbPrinter {
    /// `usb://Make/Model?serial=..` (plus the device node for lp devices).
    pub fn uri(&self) -> PrinterUri {
        PrinterUri {
            scheme: Scheme::Usb,
            host: self.make.clone(),
            port: 0,
            path: self.model.clone(),
            serial: (!self.serial.is_empty()).then(|| self.serial.clone()),
            // the device node when there is one, else the port path
            device: match &self.backend {
                Backend::DevicePath(p) => Some(p.clone()),
                _ if !self.port.is_empty() => Some(self.port.clone()),
                _ => None,
            },
        }
    }

    pub fn from_id(id: &DeviceId, serial: &str, backend: Backend) -> UsbPrinter {
        Self::from_id_at(id, serial, backend, "")
    }

    pub fn from_id_at(id: &DeviceId, serial: &str, backend: Backend, port: &str) -> UsbPrinter {
        UsbPrinter {
            port: axross_printer_core::text::sanitize(port, 40),
            make: axross_printer_core::text::sanitize(&id.mfg, 60),
            model: axross_printer_core::text::sanitize(&id.mdl, 80),
            serial: axross_printer_core::text::sanitize(if id.sn.is_empty() { serial } else { &id.sn }, 60),
            device_id: axross_printer_core::text::sanitize(&id.raw, 500),
            languages: id.languages(),
            backend,
        }
    }
}

/// All USB printers this machine can reach. Never blocks for long: the
/// sysfs reads are local files and nusb's enumeration is a bus listing.
pub fn list() -> Vec<UsbPrinter> {
    let mut out: Vec<UsbPrinter> = Vec::new();
    #[cfg(target_os = "linux")]
    out.extend(lp::list(std::path::Path::new("/")));
    #[cfg(windows)]
    out.extend(windows::list());
    // nusb finds the devices the lp driver does not hold (and all on macOS)
    for p in nusb_backend::list() {
        // the same device through the lp driver and through nusb: same port
        // path; without one, same model and serial (never for an empty serial)
        let dup = out.iter().any(|o| {
            if !o.port.is_empty() && !p.port.is_empty() {
                o.port == p.port
            } else {
                !o.serial.is_empty() && o.serial == p.serial && o.model == p.model
            }
        });
        if !dup {
            out.push(p);
        }
    }
    out
}

/// Which saved/entered USB address is which printer now.
pub fn find(uri: &PrinterUri) -> Result<UsbPrinter> {
    if uri.scheme != Scheme::Usb {
        return Err(Error::Usage(t!("err.usb.not_usb")));
    }
    select(&list(), uri)
}

fn at_device(p: &UsbPrinter, dev: &str) -> bool {
    matches!(&p.backend, Backend::DevicePath(d) if d == dev) || (!p.port.is_empty() && p.port == dev)
}

/// Pick the printer an address names out of `all`. A job must never go to a
/// printer by luck: when two printers fit the address (two identical models,
/// especially ones without a serial number) the answer is an error that lists
/// them by port path, and the address then needs `path=<port>`.
pub fn select(all: &[UsbPrinter], uri: &PrinterUri) -> Result<UsbPrinter> {
    let model_ok = |p: &&UsbPrinter| p.make.eq_ignore_ascii_case(&uri.host) && p.model.eq_ignore_ascii_case(&uri.path);
    let serial_ok = |p: &&UsbPrinter| uri.serial.as_ref().is_none_or(|s| *s == p.serial);
    let cands: Vec<&UsbPrinter> = all.iter().filter(model_ok).filter(serial_ok).collect();
    // an explicit device node or port narrows the candidates, but a stale
    // one (the printer was moved) does not select a different printer
    if let Some(dev) = &uri.device {
        let at: Vec<&&UsbPrinter> = cands.iter().filter(|p| at_device(p, dev)).collect();
        if at.len() == 1 {
            return Ok((**at[0]).clone());
        }
        if cands.is_empty()
            && let Some(p) = all.iter().find(|p| at_device(p, dev))
        {
            return Ok(p.clone());
        }
        // The saved port is gone. Without a serial number in the address, one
        // printer of the same name somewhere else may be another printer (a
        // second identical one while the first is unplugged): say so, never print.
        if at.is_empty() && uri.serial.is_none() && cands.len() == 1 {
            let now = if !cands[0].port.is_empty() { cands[0].port.clone() } else { t!("err.usb.another_port") };
            return Err(Error::Unreachable(t!(
                "err.usb.moved",
                make = uri.host.as_str(),
                model = uri.path.as_str(),
                dev = dev.to_string(),
                now = now
            )));
        }
    }
    match cands.len() {
        1 => Ok(cands[0].clone()),
        0 => Err(Error::Unreachable(t!("err.usb.none", make = uri.host.as_str(), model = uri.path.as_str()))),
        n => {
            let list: Vec<String> = cands
                .iter()
                .map(|p| {
                    let at = if !p.port.is_empty() {
                        p.port.clone()
                    } else if let Backend::DevicePath(d) = &p.backend {
                        d.clone()
                    } else {
                        t!("usb.unknown_port")
                    };
                    t!(
                        "usb.at_serial",
                        at = at,
                        serial = if p.serial.is_empty() { t!("usb.no_serial") } else { p.serial.clone() }
                    )
                })
                .collect();
            Err(Error::Usage(t!(
                "err.usb.ambiguous",
                n = n,
                make = uri.host.as_str(),
                model = uri.path.replace(' ', "%20"),
                list = list.join("; "),
                port = cands
                    .iter()
                    .find_map(|p| (!p.port.is_empty()).then(|| p.port.clone()))
                    .unwrap_or_else(|| "1-2".into())
            )))
        }
    }
}

/// Run a blocking device write on its own thread; wait with a deadline and a
/// cancel token. `make` opens the device (on that thread, so a blocking
/// open cannot hang the caller either).
pub fn write_budgeted(
    make: impl FnOnce() -> Result<Box<dyn Write>> + Send + 'static,
    data: Arc<Vec<u8>>,
    deadline: Deadline,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(u64),
) -> Result<u64> {
    let done = Arc::new(AtomicBool::new(false));
    let stop = Arc::new(AtomicBool::new(false));
    let written = Arc::new(AtomicU64::new(0));
    let (tx, rx) = std::sync::mpsc::channel::<Result<()>>();
    {
        let (done, stop, written, data) = (done.clone(), stop.clone(), written.clone(), data.clone());
        std::thread::Builder::new()
            .name("usb-write".into())
            .spawn(move || {
                let r = (|| -> Result<()> {
                    let mut w = make()?;
                    for chunk in data.chunks(64 * 1024) {
                        if stop.load(Ordering::SeqCst) {
                            return Err(Error::Cancelled);
                        }
                        w.write_all(chunk)
                            .map_err(|e| Error::Unreachable(t!("err.usb.write", detail = e.to_string())))?;
                        written.fetch_add(chunk.len() as u64, Ordering::SeqCst);
                    }
                    w.flush().map_err(|e| Error::Unreachable(t!("err.usb.write", detail = e.to_string())))?;
                    Ok(())
                })();
                done.store(true, Ordering::SeqCst);
                let _ = tx.send(r);
            })
            .map_err(|e| Error::Local(e.to_string()))?;
    }
    let mut last_progress = 0;
    // the printer may take a long time per page: only a stall of 90 s fails the job
    let mut last_change = std::time::Instant::now();
    loop {
        let w = written.load(Ordering::SeqCst);
        if w != last_progress {
            last_progress = w;
            last_change = std::time::Instant::now();
            progress(w);
        }
        if cancel.is_cancelled() {
            stop.store(true, Ordering::SeqCst);
            return Err(Error::Cancelled);
        }
        if deadline.expired() || last_change.elapsed() > Duration::from_secs(90) {
            stop.store(true, Ordering::SeqCst);
            return Err(Error::Timeout(t!("err.usb.no_data")));
        }
        match rx.recv_timeout(deadline.slice(Duration::from_millis(50))) {
            Ok(r) => {
                r?;
                progress(data.len() as u64);
                return Ok(data.len() as u64);
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => return Err(Error::Unreachable(t!("err.usb.writer_stopped"))),
        }
    }
}

/// Send one job to a USB printer.
pub fn send(
    printer: &UsbPrinter,
    data: Arc<Vec<u8>>,
    deadline: Deadline,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(u64),
) -> Result<u64> {
    let backend = printer.backend.clone();
    write_budgeted(
        move || match backend {
            Backend::DevicePath(p) => {
                let f = std::fs::OpenOptions::new().write(true).open(&p).map_err(|e| {
                    Error::Unreachable(t!("err.usb.device_path", path = p.as_str(), detail = e.to_string()))
                })?;
                Ok(Box::new(f) as Box<dyn Write>)
            }
            Backend::Nusb { vid, pid, bus, addr, interface } => {
                nusb_backend::open_writer(vid, pid, &bus, addr, interface)
            }
        },
        data,
        deadline,
        cancel,
        progress,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

    struct Slow(Arc<AtomicU64>);
    impl Write for Slow {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            std::thread::sleep(Duration::from_millis(30));
            self.0.fetch_add(b.len() as u64, Ordering::SeqCst);
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    struct Stuck;
    impl Write for Stuck {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            std::thread::sleep(Duration::from_secs(30));
            Ok(0)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_normal_write_reports_progress() {
        let sink = Arc::new(AtomicU64::new(0));
        let s2 = sink.clone();
        let data = Arc::new(vec![1u8; 300_000]);
        let mut seen = Vec::new();
        let n = write_budgeted(
            move || Ok(Box::new(Slow(s2)) as Box<dyn Write>),
            data,
            Deadline::after(Duration::from_secs(10)),
            &CancelToken::new(),
            &mut |p| seen.push(p),
        )
        .unwrap();
        assert_eq!(n, 300_000);
        assert_eq!(sink.load(Ordering::SeqCst), 300_000);
        assert_eq!(*seen.last().unwrap(), 300_000);
    }

    #[test]
    fn a_stuck_device_times_out_in_time() {
        let t = std::time::Instant::now();
        let e = write_budgeted(
            || Ok(Box::new(Stuck) as Box<dyn Write>),
            Arc::new(vec![0u8; 10]),
            Deadline::after(Duration::from_secs(1)),
            &CancelToken::new(),
            &mut |_| {},
        )
        .unwrap_err();
        assert!(matches!(e, Error::Timeout(_)));
        assert!(t.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn cancel_works_and_open_errors_pass_through() {
        let c = CancelToken::new();
        let c2 = c.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            c2.cancel()
        });
        let t = std::time::Instant::now();
        let e = write_budgeted(
            || Ok(Box::new(Stuck) as Box<dyn Write>),
            Arc::new(vec![0u8; 10]),
            Deadline::after(Duration::from_secs(20)),
            &c,
            &mut |_| {},
        )
        .unwrap_err();
        assert_eq!(e, Error::Cancelled);
        assert!(t.elapsed() < Duration::from_secs(3));
        let e = write_budgeted(
            || Err(Error::Unreachable("no device".into())),
            Arc::new(vec![0u8; 10]),
            Deadline::after(Duration::from_secs(5)),
            &CancelToken::new(),
            &mut |_| {},
        )
        .unwrap_err();
        assert!(matches!(e, Error::Unreachable(_)));
    }

    #[test]
    fn find_without_a_printer_is_a_clear_error() {
        let u = PrinterUri::parse("usb://Nobody/Nothing%20999?serial=XYZ").unwrap();
        let e = find(&u).unwrap_err();
        assert!(matches!(e, Error::Unreachable(_)), "{e:?}");
    }

    fn fake(model: &str, serial: &str, port: &str, node: Option<&str>) -> UsbPrinter {
        let id = DeviceId::parse(&format!("MFG:HP;MDL:{model};"));
        let backend = match node {
            Some(n) => Backend::DevicePath(n.into()),
            None => Backend::Nusb { vid: 1, pid: 2, bus: "1".into(), addr: 5, interface: 0 },
        };
        UsbPrinter::from_id_at(&id, serial, backend, port)
    }

    #[test]
    fn two_identical_printers_without_a_serial_are_an_ambiguity_not_a_guess() {
        axross_printer_core::use_english_for_tests();
        let all = vec![fake("P1102", "", "1-2", None), fake("P1102", "", "1-4.1", None)];
        let u = PrinterUri::parse("usb://HP/P1102").unwrap();
        let e = select(&all, &u).unwrap_err();
        match &e {
            Error::Usage(m) => {
                assert!(m.contains("2 USB printers match"), "{m}");
                assert!(m.contains("1-2") && m.contains("1-4.1"), "{m}");
                assert!(m.contains("?path="), "{m}");
            }
            o => panic!("{o:?}"),
        }
        // the port path in the address picks one
        let u = PrinterUri::parse("usb://HP/P1102?path=1-4.1").unwrap();
        assert_eq!(select(&all, &u).unwrap().port, "1-4.1");
        // the same printer later on another port: the stale path is not a guess either
        let u = PrinterUri::parse("usb://HP/P1102?path=1-9").unwrap();
        assert!(select(&all, &u).is_err());
        // one printer only, on another port than the saved one, and nothing in
        // the address that tells it is the same printer: not a guess either
        let e = select(&all[..1], &u).unwrap_err();
        assert!(matches!(&e, Error::Unreachable(m) if m.contains("1-9") && m.contains("1-2")), "{e:?}");
        // without any saved path it is the only printer of its name: found
        assert_eq!(select(&all[..1], &PrinterUri::parse("usb://HP/P1102").unwrap()).unwrap().port, "1-2");
        // a serial number in the address is an identity: the move does not matter
        let one = vec![fake("P1102", "AAA", "1-2", None)];
        let u = PrinterUri::parse("usb://HP/P1102?serial=AAA&path=1-9").unwrap();
        assert_eq!(select(&one, &u).unwrap().port, "1-2");
    }

    #[test]
    fn serials_tell_identical_models_apart_and_a_missing_one_is_not_a_match() {
        let all = vec![fake("P1102", "AAA", "1-2", None), fake("P1102", "BBB", "1-3", None)];
        assert_eq!(select(&all, &PrinterUri::parse("usb://HP/P1102?serial=BBB").unwrap()).unwrap().port, "1-3");
        // no serial in the address and two printers: ambiguous
        assert!(select(&all, &PrinterUri::parse("usb://HP/P1102").unwrap()).is_err());
        // two clones that report the same serial
        let same = vec![fake("P1102", "0000", "1-2", None), fake("P1102", "0000", "1-3", Some("/dev/usb/lp0"))];
        assert!(select(&same, &PrinterUri::parse("usb://HP/P1102?serial=0000").unwrap()).is_err());
        assert_eq!(
            select(&same, &PrinterUri::parse("usb://HP/P1102?serial=0000&path=/dev/usb/lp0").unwrap()).unwrap().port,
            "1-3"
        );
    }

    #[test]
    fn the_uri_of_a_printer_carries_its_port() {
        let p = fake("P1102", "", "1-2.3", None);
        assert_eq!(p.uri().to_string(), "usb://HP/P1102?path=1-2.3");
        assert_eq!(select(std::slice::from_ref(&p), &p.uri()).unwrap(), p);
    }

    #[test]
    fn uri_of_a_printer() {
        let id = DeviceId::parse("MFG:HP;MDL:LaserJet P1102;CMD:PCL,PJL,POSTSCRIPT;SN:ABC123;");
        let p = UsbPrinter::from_id(&id, "", Backend::DevicePath("/dev/usb/lp0".into()));
        assert_eq!(p.uri().to_string(), "usb://HP/LaserJet%20P1102?serial=ABC123&path=/dev/usb/lp0");
        assert_eq!(p.languages, vec![Language::Pcl, Language::PostScript]);
    }
}
