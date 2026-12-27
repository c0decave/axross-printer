//! A minimal, bounded BER reader and writer: just what SNMP v1/v2c needs.

use axross_printer_core::{Error, Result};

pub const INTEGER: u8 = 0x02;
pub const OCTETS: u8 = 0x04;
pub const NULL: u8 = 0x05;
pub const OID: u8 = 0x06;
pub const SEQUENCE: u8 = 0x30;

pub const MAX_OID: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Int(i64),
    Uint(u64),
    Str(Vec<u8>),
    Oid(Vec<u32>),
    Null,
    /// noSuchObject, noSuchInstance, endOfMibView
    Missing,
    Other(u8),
}

fn bad(m: impl AsRef<str>) -> Error {
    Error::Protocol(t!("err.snmp.detail", detail = m.as_ref()))
}

/// One TLV: tag, value, rest.
pub fn tlv(b: &[u8]) -> Result<(u8, &[u8], &[u8])> {
    let tag = *b.first().ok_or_else(|| bad(t!("err.snmp.truncated")))?;
    let l0 = *b.get(1).ok_or_else(|| bad(t!("err.snmp.truncated")))? as usize;
    let (len, off) = if l0 < 0x80 {
        (l0, 2)
    } else {
        let n = l0 & 0x7f;
        if n == 0 || n > 3 {
            return Err(bad(t!("err.snmp.bad_length")));
        }
        let mut v = 0usize;
        for i in 0..n {
            v = (v << 8) | *b.get(2 + i).ok_or_else(|| bad(t!("err.snmp.truncated")))? as usize;
        }
        (v, 2 + n)
    };
    let end = off.checked_add(len).ok_or_else(|| bad(t!("err.snmp.bad_length")))?;
    let body = b.get(off..end).ok_or_else(|| bad(t!("err.snmp.beyond")))?;
    Ok((tag, body, &b[end..]))
}

pub fn put_len(out: &mut Vec<u8>, n: usize) {
    if n < 0x80 {
        out.push(n as u8);
    } else if n < 0x100 {
        out.extend_from_slice(&[0x81, n as u8]);
    } else {
        out.extend_from_slice(&[0x82, (n >> 8) as u8, n as u8]);
    }
}

pub fn put(out: &mut Vec<u8>, tag: u8, body: &[u8]) {
    out.push(tag);
    put_len(out, body.len());
    out.extend_from_slice(body);
}

pub fn int_bytes(v: i64) -> Vec<u8> {
    let mut b = v.to_be_bytes().to_vec();
    while b.len() > 1 && ((b[0] == 0 && b[1] & 0x80 == 0) || (b[0] == 0xff && b[1] & 0x80 != 0)) {
        b.remove(0);
    }
    b
}

pub fn put_int(out: &mut Vec<u8>, v: i64) {
    put(out, INTEGER, &int_bytes(v));
}

pub fn encode_oid(oid: &[u32]) -> Result<Vec<u8>> {
    if oid.len() < 2 || oid.len() > MAX_OID || oid[0] > 2 || (oid[0] < 2 && oid[1] >= 40) {
        return Err(bad("bad OID"));
    }
    let mut b = Vec::new();
    let mut push = |mut v: u32| {
        let mut tmp = vec![(v & 0x7f) as u8];
        v >>= 7;
        while v > 0 {
            tmp.push(0x80 | (v & 0x7f) as u8);
            v >>= 7;
        }
        tmp.reverse();
        b.extend(tmp);
    };
    push(oid[0] * 40 + oid[1]);
    for &s in &oid[2..] {
        push(s);
    }
    Ok(b)
}

pub fn decode_oid(b: &[u8]) -> Result<Vec<u32>> {
    if b.is_empty() {
        return Err(bad("empty OID"));
    }
    let mut out: Vec<u32> = Vec::new();
    let mut cur: u64 = 0;
    let mut first = true;
    let mut open = false;
    for &x in b {
        cur = (cur << 7) | (x & 0x7f) as u64;
        open = x & 0x80 != 0;
        if cur > (u32::MAX as u64) + 80 {
            return Err(bad("OID arc too large"));
        }
        if !open {
            if first {
                let (a, c) = if cur < 80 { (cur / 40, cur % 40) } else { (2, cur - 80) };
                out.push(a as u32);
                out.push(u32::try_from(c).map_err(|_| bad("OID arc too large"))?);
                first = false;
            } else {
                out.push(u32::try_from(cur).map_err(|_| bad("OID arc too large"))?);
            }
            cur = 0;
            if out.len() > MAX_OID {
                return Err(bad("OID too long"));
            }
        }
    }
    if open {
        return Err(bad("truncated OID"));
    }
    Ok(out)
}

pub fn decode_value(tag: u8, b: &[u8]) -> Value {
    match tag {
        INTEGER if !b.is_empty() && b.len() <= 8 => {
            let mut v: i64 = if b[0] & 0x80 != 0 { -1 } else { 0 };
            for &x in b {
                v = (v << 8) | x as i64;
            }
            Value::Int(v)
        }
        // Counter32 (0x41), Gauge32 (0x42), TimeTicks (0x43), Counter64 (0x46)
        0x41 | 0x42 | 0x43 | 0x46 if !b.is_empty() && b.len() <= 9 => {
            let mut v: u64 = 0;
            for &x in b {
                v = (v << 8) | x as u64;
            }
            Value::Uint(v)
        }
        OCTETS | 0x44 => Value::Str(b.iter().copied().take(4096).collect()),
        OID => decode_oid(b).map(Value::Oid).unwrap_or(Value::Other(tag)),
        NULL => Value::Null,
        0x80..=0x82 => Value::Missing,
        t => Value::Other(t),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oid_round_trip() {
        for oid in [
            vec![1, 3, 6, 1, 2, 1, 1, 1, 0],
            vec![1, 3, 6, 1, 4, 1, 11, 2, 3, 9, 1],
            vec![2, 100, 3],
            vec![1, 3, 6, 1, 2, 1, 43, 11, 1, 1, 9, 1, 300000],
        ] {
            let e = encode_oid(&oid).unwrap();
            assert_eq!(decode_oid(&e).unwrap(), oid, "{oid:?}");
        }
        // sysDescr.0 known encoding
        assert_eq!(encode_oid(&[1, 3, 6, 1, 2, 1, 1, 1, 0]).unwrap(), [0x2b, 6, 1, 2, 1, 1, 1, 0]);
        assert!(encode_oid(&[1]).is_err());
        assert!(encode_oid(&[3, 1]).is_err());
    }

    #[test]
    fn ints() {
        assert_eq!(int_bytes(0), [0]);
        assert_eq!(int_bytes(127), [127]);
        assert_eq!(int_bytes(128), [0, 128]);
        assert_eq!(int_bytes(-1), [0xff]);
        assert_eq!(int_bytes(-129), [0xff, 0x7f]);
        assert_eq!(decode_value(INTEGER, &[0xff, 0x7f]), Value::Int(-129));
    }

    #[test]
    fn lengths() {
        let mut v = Vec::new();
        put(&mut v, OCTETS, &vec![7u8; 300]);
        let (t, body, rest) = tlv(&v).unwrap();
        assert_eq!((t, body.len(), rest.len()), (OCTETS, 300, 0));
        assert!(tlv(&[0x04, 0x84, 0xff, 0xff, 0xff, 0xff]).is_err());
        assert!(tlv(&[0x04, 0x05, 1, 2]).is_err());
        assert!(tlv(&[]).is_err());
    }
}
