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
    /// The address is not in a private range (a global IPv6 address): the
    /// user is asked to check it is the printer they mean. Public IPv4
    /// addresses are never listed.
    pub off_network: bool,
}

fn truthy(s: &str) -> Option<bool> {
    match s.to_ascii_uppercase().as_str() {
        "T" | "TRUE" | "1" => Some(true),
        "F" | "FALSE" | "0" => Some(false),
        _ => None,
    }
}

/// Where an address of a record may point: a private network, a link-local
/// or unique-local address are fine; a global IPv6 address is allowed but
/// marked; a public IPv4 address is refused (a spoofed record must not send
/// the documents of a user who picked "Office printer" to an internet host).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Reach {
    Private,
    Marked,
}

fn reach(a: &IpAddr) -> Option<Reach> {
    match a {
        IpAddr::V4(v) => {
            if v.is_loopback() || v.is_unspecified() || v.is_multicast() || v.is_broadcast() {
                return None;
            }
            let o = v.octets();
            // private, link-local, CGNAT/tailnet (100.64/10)
            (v.is_private() || v.is_link_local() || (o[0] == 100 && (64..128).contains(&o[1])))
                .then_some(Reach::Private)
        }
        IpAddr::V6(v) => {
            let s0 = v.segments()[0];
            if v.is_loopback() || v.is_unspecified() || v.is_multicast() || (s0 & 0xffc0) == 0xfe80 {
                return None; // link-local needs a scope id we do not have
            }
            if (s0 & 0xfe00) == 0xfc00 {
                Some(Reach::Private) // unique local
            } else if (s0 & 0xe000) == 0x2000 {
                Some(Reach::Marked) // global unicast: printers do get these by SLAAC
            } else {
                None
            }
        }
    }
}

fn pick_addr(addrs: &[IpAddr]) -> Option<(IpAddr, Reach)> {
    addrs.iter().filter_map(|a| reach(a).map(|r| (*a, r))).min_by_key(|(a, r)| (*r, a.is_ipv6()))
}

/// Merge instances into printers. Two records are one printer only when the
/// host (the address) AND the UUID agree: a peer that copies a real printer's
/// UUID gets its own row, never a place in the real printer's list.
pub fn merge(found: Vec<Found>) -> Vec<Discovered> {
    let mut map: BTreeMap<String, Discovered> = BTreeMap::new();
    for f in found {
        let Some((ip, rch)) = pick_addr(&f.addrs) else { continue };
        if f.port == 0 {
            continue;
        }
        let uuid = f.txt.get("UUID").or_else(|| f.txt.get("uuid")).cloned().unwrap_or_default();
        let key = if uuid.is_empty() {
            format!("name:{}@{ip}", f.instance.to_lowercase())
        } else {
            format!("uuid:{}@{ip}", uuid.to_lowercase())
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
        let ipp_path = || {
            let p = format!("/{}", rp.trim_start_matches('/'));
            let p = if p == "/" { "/ipp/print".to_string() } else { p };
            axross_printer_core::uri::valid_ipp_path(&p).then_some(p)
        };
        let uri = match f.service.as_str() {
            s if s.starts_with("_ipps._tcp") || s.starts_with("_ipp-tls._tcp") => {
                ipp_path().map(|p| make(Scheme::Ipps, f.port, &p))
            }
            s if s.starts_with("_ipp._tcp") => ipp_path().map(|p| make(Scheme::Ipp, f.port, &p)),
            s if s.starts_with("_pdl-datastream._tcp") => Some(make(Scheme::Socket, f.port, "")),
            s if s.starts_with("_printer._tcp") => {
                let q = rp.trim_start_matches('/');
                axross_printer_core::uri::valid_queue_name(q).then(|| make(Scheme::Lpd, f.port, q))
            }
            _ => None,
        };
        let Some(uri) = uri else {
            log::warn!("mDNS: ignoring a record of {:?} with an unusable path", f.instance);
            continue;
        };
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
            off_network: rch == Reach::Marked,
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
    let daemon =
        mdns_sd::ServiceDaemon::new().map_err(|e| Error::Unreachable(t!("err.mdns", detail = e.to_string())))?;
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

    fn at(ip: &str, mut f: Found) -> Found {
        f.addrs = vec![ip.parse().unwrap()];
        f
    }

    #[test]
    fn a_peer_that_copies_a_uuid_does_not_join_the_real_printer() {
        let real = at(
            "192.168.1.50",
            found("Office", "_ipp._tcp.local.", 631, &[("rp", "ipp/print"), ("UUID", "abc"), ("ty", "Real")]),
        );
        let mut rogue = at(
            "192.168.1.66",
            found("Office", "_ipps._tcp.local.", 631, &[("rp", "ipp/print"), ("UUID", "ABC"), ("ty", "Fake")]),
        );
        rogue.host = "evil.local.".into();
        let rogue_raw =
            at("192.168.1.66", found("Office raw", "_pdl-datastream._tcp.local.", 9100, &[("UUID", "abc")]));
        let m = merge(vec![rogue.clone(), real, rogue_raw]);
        assert_eq!(m.len(), 2, "{m:?}");
        for d in &m {
            // every row has the URIs of ONE host only
            let hosts: std::collections::BTreeSet<_> = d.uris.iter().map(|u| u.host.clone()).collect();
            assert_eq!(hosts.len(), 1, "{d:?}");
            assert_eq!(hosts.iter().next().unwrap(), &d.host);
        }
        let real_row = m.iter().find(|d| d.host == "192.168.1.50").unwrap();
        assert_eq!(real_row.make_model, "Real");
        assert_eq!(real_row.uris.len(), 1);
    }

    #[test]
    fn crlf_and_odd_characters_in_rp_are_dropped() {
        for rp in ["ipp/print\r\nHost: evil", "a b", "x?y=1", "x#f", "../etc", "a//b", "é", "a%0d%0a", "a\\b", "%zz"] {
            let m = merge(vec![at("192.168.1.50", found("P", "_ipp._tcp.local.", 631, &[("rp", rp)]))]);
            assert!(m.is_empty(), "{rp:?} -> {m:?}");
        }
        // the printer is still listed over its other services
        let m = merge(vec![
            at("192.168.1.50", found("P", "_ipp._tcp.local.", 631, &[("rp", "bad\r\npath"), ("UUID", "u")])),
            at("192.168.1.50", found("P raw", "_pdl-datastream._tcp.local.", 9100, &[("UUID", "u")])),
        ]);
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].uris.len(), 1);
        assert_eq!(m[0].uris[0].to_string(), "socket://192.168.1.50");
        // a queue name with a newline is no LPD queue
        let m = merge(vec![at("192.168.1.50", found("P", "_printer._tcp.local.", 515, &[("rp", "q\n\x05x")]))]);
        assert!(m.is_empty());
        // a good path is kept, escapes included
        let m = merge(vec![at("192.168.1.50", found("P", "_ipp._tcp.local.", 631, &[("rp", "printers/My%20Laser")]))]);
        assert_eq!(m[0].uris[0].path, "/printers/My%20Laser");
    }

    #[test]
    fn public_addresses_are_refused_or_marked() {
        // a public IPv4 address is never listed
        assert!(merge(vec![at("8.8.8.8", found("P", "_ipp._tcp.local.", 631, &[("rp", "ipp/print")]))]).is_empty());
        assert!(merge(vec![at("93.184.216.34", found("P", "_pdl-datastream._tcp.local.", 9100, &[]))]).is_empty());
        // private ranges are fine
        for ip in ["10.1.2.3", "172.16.0.9", "192.168.0.7", "169.254.3.4", "fd00::5"] {
            let m = merge(vec![at(ip, found("P", "_ipp._tcp.local.", 631, &[("rp", "ipp/print")]))]);
            assert_eq!(m.len(), 1, "{ip}");
            assert!(!m[0].off_network, "{ip}");
        }
        // a global IPv6 address is listed but marked (the GUI and CLI say so)
        let m = merge(vec![at("2001:db8::9", found("P", "_ipp._tcp.local.", 631, &[("rp", "ipp/print")]))]);
        assert_eq!(m.len(), 1);
        assert!(m[0].off_network);
        // a record with both a public and a private address uses the private one
        let mut f = found("P", "_ipp._tcp.local.", 631, &[("rp", "ipp/print")]);
        f.addrs = vec!["8.8.8.8".parse().unwrap(), "192.168.1.9".parse().unwrap()];
        assert_eq!(merge(vec![f])[0].host, "192.168.1.9");
        // port 0 is no service
        assert!(merge(vec![at("10.0.0.1", found("P", "_ipp._tcp.local.", 0, &[("rp", "x")]))]).is_empty());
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
