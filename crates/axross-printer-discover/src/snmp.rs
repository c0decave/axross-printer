//! SNMP v1/v2c, read-only: GET and GETNEXT with the community `public` as
//! the default (a community is a cleartext credential: a custom one is the
//! caller's choice and never logged). Printer-MIB (RFC 3805) and Host
//! Resources (RFC 2790) OIDs: the only way to learn languages and supplies
//! of a raw-9100-only printer without PJL. **[verify OIDs against RFC 3805]**

use crate::ber::{self, Value, put, put_int, tlv};
use axross_printer_core::caps::{PrinterState, PrinterStatus, Supply};
use axross_printer_core::{CancelToken, Deadline, Error, Language, Result};
use std::net::{ToSocketAddrs, UdpSocket};
use std::time::Duration;

pub const SYS_DESCR: &[u32] = &[1, 3, 6, 1, 2, 1, 1, 1, 0];
pub const PRT_GENERAL_NAME: &[u32] = &[1, 3, 6, 1, 2, 1, 43, 5, 1, 1, 16];
pub const HR_DEVICE_STATUS: &[u32] = &[1, 3, 6, 1, 2, 1, 25, 3, 2, 1, 5];
pub const HR_PRINTER_STATUS: &[u32] = &[1, 3, 6, 1, 2, 1, 25, 3, 5, 1, 1];
pub const HR_PRINTER_ERROR: &[u32] = &[1, 3, 6, 1, 2, 1, 25, 3, 5, 1, 2];
pub const SUPPLIES: &[u32] = &[1, 3, 6, 1, 2, 1, 43, 11, 1, 1];
pub const INTERPRETERS: &[u32] = &[1, 3, 6, 1, 2, 1, 43, 15, 1, 1];
/// prtGeneralSerialNumber (RFC 3805) and ifPhysAddress (RFC 1213): what says
/// which device this is. **[verify OIDs against RFC 3805]**
pub const PRT_SERIAL: &[u32] = &[1, 3, 6, 1, 2, 1, 43, 5, 1, 1, 17];
pub const IF_PHYS_ADDRESS: &[u32] = &[1, 3, 6, 1, 2, 1, 2, 2, 1, 6];
pub const LIFE_COUNT: &[u32] = &[1, 3, 6, 1, 2, 1, 43, 10, 2, 1, 4];

pub const MAX_VARBINDS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Version {
    V1 = 0,
    V2c = 1,
}

const GET: u8 = 0xa0;
const GETNEXT: u8 = 0xa1;
const RESPONSE: u8 = 0xa2;

pub fn build_request(version: Version, community: &str, pdu: u8, id: i32, oids: &[&[u32]]) -> Result<Vec<u8>> {
    let mut vbs = Vec::new();
    for o in oids {
        let mut vb = Vec::new();
        put(&mut vb, ber::OID, &ber::encode_oid(o)?);
        put(&mut vb, ber::NULL, &[]);
        put(&mut vbs, ber::SEQUENCE, &vb);
    }
    let mut body = Vec::new();
    put_int(&mut body, id as i64);
    put_int(&mut body, 0);
    put_int(&mut body, 0);
    put(&mut body, ber::SEQUENCE, &vbs);
    let mut msg = Vec::new();
    put_int(&mut msg, version as i64);
    put(&mut msg, ber::OCTETS, community.as_bytes());
    put(&mut msg, pdu, &body);
    let mut out = Vec::new();
    put(&mut out, ber::SEQUENCE, &msg);
    Ok(out)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response {
    pub id: i32,
    pub error_status: i64,
    pub binds: Vec<(Vec<u32>, Value)>,
}

pub fn parse_response(b: &[u8]) -> Result<Response> {
    let (t, msg, _) = tlv(b)?;
    if t != ber::SEQUENCE {
        return Err(Error::Protocol("SNMP: not a message".into()));
    }
    let (t, ver, rest) = tlv(msg)?;
    if t != ber::INTEGER || ver.len() != 1 || ver[0] > 1 {
        return Err(Error::Protocol("SNMP: unsupported version".into()));
    }
    let (t, _community, rest) = tlv(rest)?;
    if t != ber::OCTETS {
        return Err(Error::Protocol("SNMP: no community".into()));
    }
    let (t, pdu, _) = tlv(rest)?;
    if t != RESPONSE {
        return Err(Error::Protocol("SNMP: not a response".into()));
    }
    let (_, id, rest) = tlv(pdu)?;
    let (_, es, rest) = tlv(rest)?;
    let (_, _ei, rest) = tlv(rest)?;
    let (t, mut vbs, _) = tlv(rest)?;
    if t != ber::SEQUENCE {
        return Err(Error::Protocol("SNMP: no variable bindings".into()));
    }
    let as_int = |b: &[u8]| match ber::decode_value(ber::INTEGER, b) {
        Value::Int(v) => v,
        _ => 0,
    };
    let mut binds = Vec::new();
    while !vbs.is_empty() {
        if binds.len() >= MAX_VARBINDS {
            return Err(Error::Protocol("SNMP: too many bindings".into()));
        }
        let (_, vb, r) = tlv(vbs)?;
        vbs = r;
        let (ot, oid, r2) = tlv(vb)?;
        if ot != ber::OID {
            return Err(Error::Protocol("SNMP: bad binding".into()));
        }
        let (vt, val, _) = tlv(r2)?;
        binds.push((ber::decode_oid(oid)?, ber::decode_value(vt, val)));
    }
    Ok(Response { id: as_int(id) as i32, error_status: as_int(es), binds })
}

pub struct Snmp {
    sock: UdpSocket,
    pub community: String,
    pub version: Version,
    next_id: i32,
}

impl Snmp {
    pub fn new(host: &str, port: u16, community: &str, version: Version) -> Result<Snmp> {
        let addr = (host, port)
            .to_socket_addrs()
            .map_err(Error::from)?
            .next()
            .ok_or_else(|| Error::Unreachable("no address".into()))?;
        let bind = if addr.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" };
        let sock = UdpSocket::bind(bind).map_err(Error::from)?;
        sock.connect(addr).map_err(Error::from)?;
        Ok(Snmp { sock, community: community.to_string(), version, next_id: (std::process::id() as i32) & 0xffff })
    }

    fn exchange(&mut self, pdu: u8, oids: &[&[u32]], wait: Duration, cancel: &CancelToken) -> Result<Response> {
        self.next_id = self.next_id.wrapping_add(1);
        let id = self.next_id;
        let req = build_request(self.version, &self.community, pdu, id, oids)?;
        let deadline = Deadline::after(wait);
        let mut buf = vec![0u8; 65535];
        let mut tries = 0;
        loop {
            if tries < 2 {
                self.sock.send(&req).map_err(Error::from)?;
                tries += 1;
            }
            // wait half of the time for the first try
            let step = if tries == 1 { wait / 2 } else { deadline.remaining() };
            let until = Deadline::after(step.min(deadline.remaining()));
            while !until.expired() {
                if cancel.is_cancelled() {
                    return Err(Error::Cancelled);
                }
                self.sock.set_read_timeout(Some(until.slice(Duration::from_millis(100))))?;
                match self.sock.recv(&mut buf) {
                    Ok(n) => match parse_response(&buf[..n]) {
                        Ok(r) if r.id == id => return Ok(r),
                        _ => {} // somebody else's or garbage: ignore
                    },
                    Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                    Err(e) => return Err(Error::Unreachable(e.to_string())),
                }
            }
            if deadline.expired() {
                return Err(Error::Timeout("the printer does not answer SNMP".into()));
            }
        }
    }

    pub fn get(&mut self, oids: &[&[u32]], wait: Duration, cancel: &CancelToken) -> Result<Vec<(Vec<u32>, Value)>> {
        let r = self.exchange(GET, oids, wait, cancel)?;
        if r.error_status != 0 && self.version == Version::V1 && r.binds.is_empty() {
            return Ok(Vec::new());
        }
        Ok(r.binds)
    }

    /// All (oid, value) under `base`, at most `limit` rows.
    pub fn walk(
        &mut self,
        base: &[u32],
        limit: usize,
        wait: Duration,
        cancel: &CancelToken,
    ) -> Result<Vec<(Vec<u32>, Value)>> {
        let deadline = Deadline::after(wait);
        let mut out = Vec::new();
        let mut cur = base.to_vec();
        while out.len() < limit {
            let r = self.exchange(GETNEXT, &[&cur], deadline.remaining().max(Duration::from_millis(200)), cancel)?;
            let Some((oid, val)) = r.binds.into_iter().next() else { break };
            if r.error_status != 0 || val == Value::Missing || !oid.starts_with(base) || oid == cur {
                break;
            }
            cur = oid.clone();
            out.push((oid, val));
        }
        Ok(out)
    }
}

fn text(v: &Value) -> String {
    match v {
        Value::Str(b) => axross_printer_core::text::sanitize(&String::from_utf8_lossy(b), 200),
        _ => String::new(),
    }
}

fn int(v: &Value) -> Option<i64> {
    match v {
        Value::Int(i) => Some(*i),
        Value::Uint(u) => i64::try_from(*u).ok(),
        _ => None,
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SnmpInfo {
    pub descr: String,
    pub name: String,
    pub languages: Vec<Language>,
    pub status: PrinterStatus,
}

/// What identifies the device: the serial number and the MAC address (empty
/// when the printer does not say).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SnmpIdentity {
    pub serial: String,
    /// Twelve lowercase hex digits.
    pub mac: String,
}

/// Ask for the serial number and the first real MAC address, within `budget`.
pub fn identity(
    host: &str,
    port: u16,
    community: &str,
    budget: Duration,
    cancel: &CancelToken,
) -> Result<SnmpIdentity> {
    let deadline = Deadline::after(budget);
    let mut s = Snmp::new(host, port, community, Version::V2c)?;
    let rem = || deadline.remaining().max(Duration::from_millis(300));
    let rows = match s.walk(PRT_SERIAL, 1, budget.min(Duration::from_secs(2)), cancel) {
        Ok(r) => r,
        Err(Error::Timeout(_)) => {
            s.version = Version::V1;
            s.walk(PRT_SERIAL, 1, rem(), cancel)?
        }
        Err(e) => return Err(e),
    };
    let mut id = SnmpIdentity { serial: rows.first().map(|(_, v)| text(v)).unwrap_or_default(), ..Default::default() };
    if let Ok(rows) = s.walk(IF_PHYS_ADDRESS, 8, rem(), cancel) {
        id.mac = rows
            .iter()
            .filter_map(|(_, v)| match v {
                Value::Str(b) if b.len() == 6 && b.iter().any(|x| *x != 0) => {
                    Some(b.iter().map(|x| format!("{x:02x}")).collect::<String>())
                }
                _ => None,
            })
            .next()
            .unwrap_or_default();
    }
    Ok(id)
}

/// prtInterpLangFamily (RFC 3805, PrtInterpreterLangFamilyTC) **[verify]**.
fn family_language(f: i64) -> Option<Language> {
    match f {
        3 => Some(Language::Pcl),
        6 => Some(Language::PostScript),
        _ => None,
    }
}

/// Everything the tool wants from one printer, with a time budget for the
/// whole thing. Missing pieces stay empty.
pub fn printer_info(
    host: &str,
    port: u16,
    community: &str,
    budget: Duration,
    cancel: &CancelToken,
) -> Result<SnmpInfo> {
    let deadline = Deadline::after(budget);
    let mut s = Snmp::new(host, port, community, Version::V2c)?;
    let first = match s.get(&[SYS_DESCR], budget.min(Duration::from_secs(2)), cancel) {
        Ok(v) => v,
        Err(Error::Timeout(_)) => {
            // some printers answer v1 only
            s.version = Version::V1;
            s.get(&[SYS_DESCR], deadline.remaining(), cancel)?
        }
        Err(e) => return Err(e),
    };
    let mut info = SnmpInfo { descr: first.first().map(|(_, v)| text(v)).unwrap_or_default(), ..Default::default() };
    let rem = || deadline.remaining().max(Duration::from_millis(300));
    if let Ok(rows) = s.walk(PRT_GENERAL_NAME, 2, rem(), cancel) {
        info.name = rows.first().map(|(_, v)| text(v)).unwrap_or_default();
    }
    // status: hrPrinterStatus, hrPrinterDetectedErrorState
    let mut st = PrinterStatus { sources: vec!["snmp".into()], ..Default::default() };
    if let Ok(rows) = s.walk(HR_PRINTER_STATUS, 1, rem(), cancel) {
        st.state = match rows.first().and_then(|(_, v)| int(v)) {
            Some(3) => PrinterState::Idle,
            Some(4) | Some(5) => PrinterState::Processing,
            _ => PrinterState::Unknown,
        };
    }
    if let Ok(rows) = s.walk(HR_PRINTER_ERROR, 1, rem(), cancel)
        && let Some((_, Value::Str(b))) = rows.first()
    {
        st.reasons = error_state_reasons(b);
        if st
            .reasons
            .iter()
            .any(|r| ["media-empty", "media-jam", "toner-empty", "cover-open", "offline"].contains(&r.as_str()))
        {
            st.state = PrinterState::Stopped;
        }
    }
    if let Ok(rows) = s.walk(LIFE_COUNT, 1, rem(), cancel) {
        st.page_count = rows.first().and_then(|(_, v)| int(v)).and_then(|v| u64::try_from(v).ok());
    }
    if let Ok(rows) = s.walk(SUPPLIES, 64 * 9, rem(), cancel) {
        st.supplies = supplies_of(&rows);
    }
    info.status = st;
    if let Ok(rows) = s.walk(INTERPRETERS, 80, rem(), cancel) {
        info.languages = interpreters_of(&rows);
    }
    Ok(info)
}

/// hrPrinterDetectedErrorState bits (the first octet, MSB first).
pub fn error_state_reasons(b: &[u8]) -> Vec<String> {
    let names1 = [
        "media-low",
        "media-empty",
        "toner-low",
        "toner-empty",
        "cover-open",
        "media-jam",
        "offline",
        "service-requested",
    ];
    let mut v = Vec::new();
    if let Some(&b0) = b.first() {
        for (i, n) in names1.iter().enumerate() {
            // bit 0 is the most significant bit of the first octet
            if b0 & (0x80 >> i) != 0 {
                v.push(match *n {
                    "media-low" => "media-low".to_string(),
                    o => o.to_string(),
                });
            }
        }
    }
    v
}

/// prtMarkerSuppliesTable rows to supplies (column .6 description, .7 unit,
/// .8 max capacity, .9 level; level -3 = some remaining, -2 = unknown).
pub fn supplies_of(rows: &[(Vec<u32>, Value)]) -> Vec<Supply> {
    use std::collections::BTreeMap;
    let mut t: BTreeMap<u32, BTreeMap<u32, &Value>> = BTreeMap::new();
    for (oid, v) in rows {
        // SUPPLIES.<column>.<hrDeviceIndex>.<supplyIndex>
        if oid.len() >= SUPPLIES.len() + 3 && oid.starts_with(SUPPLIES) {
            let col = oid[SUPPLIES.len()];
            let idx = oid[oid.len() - 1];
            t.entry(idx).or_default().insert(col, v);
        }
    }
    t.values()
        .take(32)
        .map(|c| {
            let max = c.get(&8).and_then(|v| int(v)).unwrap_or(-2);
            let level = c.get(&9).and_then(|v| int(v)).unwrap_or(-2);
            let pct = (max > 0 && level >= 0).then(|| ((level.saturating_mul(100) / max).clamp(0, 100)) as u8);
            Supply {
                name: c.get(&6).map(|v| text(v)).unwrap_or_default(),
                kind: match c.get(&5).and_then(|v| int(v)) {
                    Some(3) => "toner",
                    Some(4) => "wasteToner",
                    Some(5) | Some(6) => "ink",
                    Some(21) => "fuser",
                    _ => "",
                }
                .to_string(),
                level: pct,
                color: None,
                low: pct.is_some_and(|p| p <= 10),
            }
        })
        .collect()
}

/// prtInterpreterTable: the family (column 2) and the description (column 5).
pub fn interpreters_of(rows: &[(Vec<u32>, Value)]) -> Vec<Language> {
    let mut out: Vec<Language> = Vec::new();
    let mut add = |l: Language| {
        if !out.contains(&l) {
            out.push(l);
        }
    };
    for (oid, v) in rows {
        if oid.len() < INTERPRETERS.len() + 2 || !oid.starts_with(INTERPRETERS) {
            continue;
        }
        match (oid[INTERPRETERS.len()], v) {
            (2, v) => {
                if let Some(l) = int(v).and_then(family_language) {
                    add(l);
                }
            }
            (5, Value::Str(b)) => {
                let d = String::from_utf8_lossy(b).to_ascii_uppercase();
                if d.contains("PCLXL") || d.contains("PCL XL") || d.contains("PCL6") || d.contains("PCL 6") {
                    add(Language::Pclxl);
                } else if d.contains("PCL") {
                    add(Language::Pcl);
                }
                if d.contains("POSTSCRIPT") {
                    add(Language::PostScript);
                }
                if d.contains("PDF") {
                    add(Language::Pdf);
                }
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::net::UdpSocket;

    /// A fake agent: answers GET and GETNEXT from a table.
    pub fn agent(
        table: BTreeMap<Vec<u32>, Value>,
        v1_only: bool,
    ) -> (u16, std::thread::JoinHandle<()>, std::sync::Arc<std::sync::atomic::AtomicBool>) {
        let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        sock.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
        let port = sock.local_addr().unwrap().port();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let s2 = stop.clone();
        let h = std::thread::spawn(move || {
            let mut buf = [0u8; 2000];
            while !s2.load(std::sync::atomic::Ordering::SeqCst) {
                let Ok((n, from)) = sock.recv_from(&mut buf) else { continue };
                // decode request by hand
                let Ok((_, msg, _)) = tlv(&buf[..n]) else { continue };
                let Ok((_, ver, r)) = tlv(msg) else { continue };
                if v1_only && ver != [0] {
                    continue;
                }
                let Ok((_, comm, r)) = tlv(r) else { continue };
                let Ok((pdu_t, pdu, _)) = tlv(r) else { continue };
                let Ok((_, id, r)) = tlv(pdu) else { continue };
                let Ok((_, _, r)) = tlv(r) else { continue };
                let Ok((_, _, r)) = tlv(r) else { continue };
                let Ok((_, vbs, _)) = tlv(r) else { continue };
                let Ok((_, vb, _)) = tlv(vbs) else { continue };
                let Ok((_, oid, _)) = tlv(vb) else { continue };
                let oid = ber::decode_oid(oid).unwrap();
                let found = if pdu_t == GET {
                    table.get(&oid).map(|v| (oid.clone(), v.clone()))
                } else {
                    table
                        .range::<Vec<u32>, _>((std::ops::Bound::Excluded(&oid), std::ops::Bound::Unbounded))
                        .next()
                        .map(|(k, v)| (k.clone(), v.clone()))
                };
                let mut vbo = Vec::new();
                let (o, v) = found.unwrap_or((oid.clone(), Value::Missing));
                put(&mut vbo, ber::OID, &ber::encode_oid(&o).unwrap());
                match v {
                    Value::Int(i) => put_int(&mut vbo, i),
                    Value::Str(s) => put(&mut vbo, ber::OCTETS, &s),
                    Value::Uint(u) => put(&mut vbo, 0x42, &ber::int_bytes(u as i64)),
                    _ => put(&mut vbo, 0x82, &[]),
                }
                let mut vbs = Vec::new();
                put(&mut vbs, ber::SEQUENCE, &vbo);
                let mut body = Vec::new();
                put(&mut body, ber::INTEGER, id);
                put_int(&mut body, 0);
                put_int(&mut body, 0);
                put(&mut body, ber::SEQUENCE, &vbs);
                let mut m = Vec::new();
                put(&mut m, ber::INTEGER, ver);
                put(&mut m, ber::OCTETS, comm);
                put(&mut m, RESPONSE, &body);
                let mut out = Vec::new();
                put(&mut out, ber::SEQUENCE, &m);
                let _ = sock.send_to(&out, from);
            }
        });
        (port, h, stop)
    }

    fn printer_table() -> BTreeMap<Vec<u32>, Value> {
        let mut t = BTreeMap::new();
        let o = |base: &[u32], tail: &[u32]| [base, tail].concat();
        t.insert(SYS_DESCR.to_vec(), Value::Str(b"Axross Test LaserJet".to_vec()));
        t.insert(o(PRT_GENERAL_NAME, &[1]), Value::Str(b"TESTPRN".to_vec()));
        t.insert(o(HR_PRINTER_STATUS, &[1]), Value::Int(3));
        t.insert(o(HR_PRINTER_ERROR, &[1]), Value::Str(vec![0b0010_0000]));
        t.insert(o(LIFE_COUNT, &[1, 1]), Value::Uint(4711));
        for (i, (n, max, lvl)) in
            [("Black Toner Cartridge", 100, 40), ("Cyan", 100, -3), ("Magenta", 200, 20)].iter().enumerate()
        {
            let idx = (i + 1) as u32;
            t.insert(o(SUPPLIES, &[6, 1, idx]), Value::Str(n.as_bytes().to_vec()));
            t.insert(o(SUPPLIES, &[8, 1, idx]), Value::Int(*max));
            t.insert(o(SUPPLIES, &[9, 1, idx]), Value::Int(*lvl));
        }
        t.insert(o(INTERPRETERS, &[2, 1, 1]), Value::Int(3));
        t.insert(o(INTERPRETERS, &[5, 1, 1]), Value::Str(b"PCL XL 3.0".to_vec()));
        t.insert(o(INTERPRETERS, &[2, 1, 2]), Value::Int(6));
        t
    }

    #[test]
    fn printer_info_from_a_fake_agent() {
        let (port, h, stop) = agent(printer_table(), false);
        let i = printer_info("127.0.0.1", port, "public", Duration::from_secs(5), &CancelToken::new()).unwrap();
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        h.join().unwrap();
        assert_eq!(i.descr, "Axross Test LaserJet");
        assert_eq!(i.name, "TESTPRN");
        assert_eq!(i.status.state, PrinterState::Idle);
        assert_eq!(i.status.reasons, vec!["toner-low"]);
        assert_eq!(i.status.page_count, Some(4711));
        assert_eq!(i.status.supplies.len(), 3);
        assert_eq!(i.status.supplies[0].level, Some(40));
        assert_eq!(i.status.supplies[1].level, None);
        assert_eq!(i.status.supplies[2].level, Some(10));
        assert!(i.status.supplies[2].low);
        assert_eq!(i.languages, vec![Language::Pcl, Language::PostScript, Language::Pclxl]);
    }

    #[test]
    fn identity_from_a_fake_agent() {
        let mut t = printer_table();
        t.insert([PRT_SERIAL, &[1]].concat(), Value::Str(b"CN12345678".to_vec()));
        t.insert([IF_PHYS_ADDRESS, &[1]].concat(), Value::Str(vec![0, 0, 0, 0, 0, 0]));
        t.insert([IF_PHYS_ADDRESS, &[2]].concat(), Value::Str(vec![0x00, 0x1b, 0xa9, 0x0a, 0xbc, 0xde]));
        let (port, h, stop) = agent(t, false);
        let i = identity("127.0.0.1", port, "public", Duration::from_secs(5), &CancelToken::new()).unwrap();
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        h.join().unwrap();
        assert_eq!((i.serial.as_str(), i.mac.as_str()), ("CN12345678", "001ba90abcde"));
    }

    #[test]
    fn v1_only_printer_falls_back() {
        let (port, h, stop) = agent(printer_table(), true);
        let i = printer_info("127.0.0.1", port, "public", Duration::from_secs(8), &CancelToken::new()).unwrap();
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        h.join().unwrap();
        assert_eq!(i.name, "TESTPRN");
    }

    #[test]
    fn silent_printer_times_out_in_time() {
        let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = sock.local_addr().unwrap().port();
        let t = std::time::Instant::now();
        let e = printer_info("127.0.0.1", port, "public", Duration::from_secs(2), &CancelToken::new()).unwrap_err();
        assert!(matches!(e, Error::Timeout(_)), "{e:?}");
        assert!(t.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn mutated_packets_never_panic() {
        let base = build_request(Version::V2c, "public", RESPONSE, 7, &[SYS_DESCR, HR_PRINTER_STATUS]).unwrap();
        // a request is not a response, but it is a well-formed message to mutate
        let mut seed = 5u32;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        for _ in 0..30000 {
            let mut m = base.clone();
            for _ in 0..(1 + rnd() % 4) {
                let i = rnd() as usize % m.len();
                m[i] = rnd() as u8;
            }
            if rnd() % 4 == 0 {
                m.truncate(rnd() as usize % m.len());
            }
            let _ = parse_response(&m);
        }
        // a response of the right shape parses
        let r = build_request(Version::V1, "c", RESPONSE, 9, &[SYS_DESCR]).unwrap();
        assert_eq!(parse_response(&r).unwrap().id, 9);
    }

    #[test]
    fn error_bits() {
        assert_eq!(error_state_reasons(&[0b1100_0000]), vec!["media-low", "media-empty"]);
        assert!(error_state_reasons(&[]).is_empty());
    }
}
