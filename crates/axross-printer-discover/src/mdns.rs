//! Printers on the local link through mDNS/DNS-SD (browse only; nothing is
//! announced). Service types and TXT keys: docs/DESIGN.md 2.6.

use axross_printer_core::{CancelToken, Deadline, Error, Language, PrinterUri, Result, Scheme};
use std::collections::BTreeMap;
use std::net::IpAddr;
use std::time::Duration;

pub const SERVICES: &[&str] = &[
    "_ipps._tcp.local.",
    "_ipp._tcp.local.",
    "_ipp-tls._tcp.local.",
    "_pdl-datastream._tcp.local.",
    "_printer._tcp.local.",
];

/// One resolved DNS-SD instance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub instance: String,
    pub service: String,
    pub host: String,
    pub addrs: Vec<IpAddr>,
    pub port: u16,
    pub txt: BTreeMap<String, String>,
}

/// A printer, merged over its services.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Discovered {
    pub name: String,
    pub make_model: String,
    pub uuid: String,
    /// Best first: ipps, ipp, socket, lpd.
    pub uris: Vec<PrinterUri>,
    /// From the `pdl` TXT key.
    pub formats: Vec<String>,
    pub languages: Vec<Language>,
    pub color: Option<bool>,
    pub duplex: Option<bool>,
    pub admin_url: String,
    pub host: String,
}

fn truthy(s: &str) -> Option<bool> {
    match s.to_ascii_uppercase().as_str() {
        "T" | "TRUE" | "1" => Some(true),
        "F" | "FALSE" | "0" => Some(false),
        _ => None,
    }
}

fn pick_addr(addrs: &[IpAddr]) -> Option<IpAddr> {
    let ok = |a: &&IpAddr| match a {
        IpAddr::V4(v) => !v.is_loopback() && !v.is_unspecified() && !v.is_multicast(),
        IpAddr::V6(v) => {
            !v.is_loopback() && !v.is_unspecified() && !v.is_multicast() && (v.segments()[0] & 0xffc0) != 0xfe80
        }
    };
    addrs.iter().filter(ok).find(|a| a.is_ipv4()).or_else(|| addrs.iter().find(ok)).copied()
}

/// Merge instances into printers: by `UUID`, else by instance name.
pub fn merge(found: Vec<Found>) -> Vec<Discovered> {
    let mut map: BTreeMap<String, Discovered> = BTreeMap::new();
    for f in found {
        let Some(ip) = pick_addr(&f.addrs) else { continue };
        let uuid = f.txt.get("UUID").or_else(|| f.txt.get("uuid")).cloned().unwrap_or_default();
        let key = if uuid.is_empty() {
            format!("name:{}", f.instance.to_lowercase())
        } else {
            format!("uuid:{}", uuid.to_lowercase())
        };
        let host = ip.to_string();
        let make = |scheme: Scheme, port: u16, path: &str| PrinterUri {
            scheme,
            host: host.clone(),
            port,
            path: path.to_string(),
            serial: None,
            device: None,
        };
        let rp = f.txt.get("rp").cloned().unwrap_or_default();
        let uri = match f.service.as_str() {
            s if s.starts_with("_ipps._tcp") || s.starts_with("_ipp-tls._tcp") => {
                Some(make(Scheme::Ipps, f.port, &format!("/{}", rp.trim_start_matches('/'))))
            }
            s if s.starts_with("_ipp._tcp") => {
                Some(make(Scheme::Ipp, f.port, &format!("/{}", rp.trim_start_matches('/'))))
            }
            s if s.starts_with("_pdl-datastream._tcp") => Some(make(Scheme::Socket, f.port, "")),
            s if s.starts_with("_printer._tcp") => {
                (!rp.is_empty()).then(|| make(Scheme::Lpd, f.port, rp.trim_start_matches('/')))
            }
            _ => None,
        };
        let Some(mut uri) = uri else { continue };
        if matches!(uri.scheme, Scheme::Ipp | Scheme::Ipps) && uri.path == "/" {
            uri.path = "/ipp/print".into();
        }
        let e = map.entry(key).or_insert_with(|| Discovered {
            name: axross_printer_core::text::sanitize(&f.instance, 80),
            make_model: String::new(),
            uuid: uuid.clone(),
            uris: Vec::new(),
            formats: Vec::new(),
            languages: Vec::new(),
            color: None,
            duplex: None,
            admin_url: String::new(),
            host: host.clone(),
        });
        if let Some(ty) = f.txt.get("ty").or_else(|| f.txt.get("product"))
            && e.make_model.is_empty()
        {
            e.make_model = axross_printer_core::text::sanitize(ty.trim_matches(['(', ')']), 100);
        }
        if let Some(pdl) = f.txt.get("pdl") {
            for m in pdl.split(',').take(40) {
                let m = m.trim().to_string();
                if !m.is_empty() && !e.formats.contains(&m) {
                    if let Some(l) = Language::from_mime(&m)
                        && !e.languages.contains(&l)
                    {
                        e.languages.push(l);
                    }
                    e.formats.push(m);
                }
            }
        }
        if f.txt.contains_key("URF") && !e.languages.contains(&Language::Urf) {
            e.languages.push(Language::Urf);
        }
        e.color = e.color.or_else(|| f.txt.get("Color").and_then(|v| truthy(v)));
        e.duplex = e.duplex.or_else(|| f.txt.get("Duplex").and_then(|v| truthy(v)));
        if e.admin_url.is_empty()
            && let Some(u) = f.txt.get("adminurl")
        {
            e.admin_url = axross_printer_core::text::sanitize(u, 200);
        }
        if !e.uris.contains(&uri) {
            e.uris.push(uri);
        }
    }
    let rank = |s: Scheme| match s {
        Scheme::Ipps => 0,
        Scheme::Ipp => 1,
        Scheme::Socket => 2,
        Scheme::Lpd => 3,
        Scheme::Usb => 4,
    };
    let mut out: Vec<Discovered> = map.into_values().collect();
    for d in &mut out {
        d.uris.sort_by_key(|u| (rank(u.scheme), u.to_string()));
    }
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

/// Browse for `wait`, calling `on_each` with the merged list whenever it
/// grows. Returns the final list. Fails with a readable error when the
/// sockets cannot be opened (no multicast).
pub fn browse(wait: Duration, cancel: &CancelToken, mut on_each: impl FnMut(&[Discovered])) -> Result<Vec<Discovered>> {
    let daemon = mdns_sd::ServiceDaemon::new().map_err(|e| Error::Unreachable(format!("mDNS: {e}")))?;
    let mut receivers = Vec::new();
    for s in SERVICES {
        match daemon.browse(s) {
            Ok(r) => receivers.push(r),
            Err(e) => log::warn!("mDNS browse {s}: {e}"),
        }
    }
    let deadline = Deadline::after(wait);
    let mut found: Vec<Found> = Vec::new();
    let mut last_count = 0;
    'outer: while !deadline.expired() {
        if cancel.is_cancelled() {
            break;
        }
        let mut any = false;
        for r in &receivers {
            while let Ok(ev) = r.try_recv() {
                any = true;
                if let mdns_sd::ServiceEvent::ServiceResolved(info) = ev {
                    let mut txt = BTreeMap::new();
                    for p in info.get_properties().iter().take(64) {
                        txt.insert(p.key().to_string(), p.val_str().to_string());
                    }
                    let mut addrs: Vec<IpAddr> = info.get_addresses_v4().into_iter().map(IpAddr::V4).collect();
                    for a in info.get_addresses() {
                        if let mdns_sd::ScopedIp::V6(v) = a {
                            addrs.push(IpAddr::V6(*v.addr()));
                        }
                    }
                    found.push(Found {
                        instance: mdns_sd::instance_name_unescaped(info.get_fullname())
                            .split("._")
                            .next()
                            .unwrap_or("")
                            .to_string(),
                        service: info.ty_domain.clone(),
                        host: info.get_hostname().to_string(),
                        addrs,
                        port: info.get_port(),
                        txt,
                    });
                    if found.len() > 512 {
                        break 'outer;
                    }
                }
            }
        }
        if any {
            let m = merge(found.clone());
            if m.len() != last_count {
                last_count = m.len();
                on_each(&m);
            }
        } else {
            std::thread::sleep(deadline.slice(Duration::from_millis(50)));
        }
    }
    let _ = daemon.shutdown();
    Ok(merge(found))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(instance: &str, service: &str, port: u16, txt: &[(&str, &str)]) -> Found {
        Found {
            instance: instance.into(),
            service: service.into(),
            host: "p.local.".into(),
            addrs: vec!["fe80::1".parse().unwrap(), "192.168.1.50".parse().unwrap()],
            port,
            txt: txt.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        }
    }

    #[test]
    fn merges_services_of_one_printer_by_uuid() {
        let m = merge(vec![
            found(
                "Office",
                "_ipp._tcp.local.",
                631,
                &[
                    ("rp", "ipp/print"),
                    ("UUID", "abc"),
                    ("ty", "HP LaserJet"),
                    ("pdl", "application/pdf,image/urf"),
                    ("Color", "T"),
                    ("Duplex", "T"),
                ],
            ),
            found("Office @ host", "_ipps._tcp.local.", 631, &[("rp", "ipp/print"), ("UUID", "abc")]),
            found("Office raw", "_pdl-datastream._tcp.local.", 9100, &[("UUID", "abc")]),
            found("Office lpd", "_printer._tcp.local.", 515, &[("rp", "raw"), ("UUID", "abc")]),
        ]);
        assert_eq!(m.len(), 1);
        let d = &m[0];
        assert_eq!(d.make_model, "HP LaserJet");
        let u: Vec<String> = d.uris.iter().map(|u| u.to_string()).collect();
        assert_eq!(
            u,
            [
                "ipps://192.168.1.50/ipp/print",
                "ipp://192.168.1.50/ipp/print",
                "socket://192.168.1.50",
                "lpd://192.168.1.50/raw"
            ]
        );
        assert_eq!(d.languages, vec![Language::Pdf, Language::Urf]);
        assert_eq!((d.color, d.duplex), (Some(true), Some(true)));
    }

    #[test]
    fn link_local_only_printers_are_skipped_and_loopback_too() {
        let mut f = found("X", "_ipp._tcp.local.", 631, &[("rp", "ipp/print")]);
        f.addrs = vec!["fe80::1".parse().unwrap(), "127.0.0.1".parse().unwrap()];
        assert!(merge(vec![f]).is_empty());
    }

    #[test]
    fn hostile_txt_is_sanitised() {
        let f = found(
            "Evil\u{1b}[31m\nprinter",
            "_ipp._tcp.local.",
            631,
            &[("rp", "ipp/print"), ("ty", "A\u{1b}B"), ("adminurl", "http://x/\u{0}")],
        );
        let m = merge(vec![f]);
        assert!(!m[0].name.contains('\u{1b}'));
        assert!(!m[0].make_model.contains('\u{1b}'));
        assert!(!m[0].admin_url.contains('\u{0}'));
    }
}
