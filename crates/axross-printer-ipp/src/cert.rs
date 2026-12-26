//! A small, bounded DER reader for the certificate summary shown in the trust
//! dialog: subject, issuer, validity. Best effort - it never decides trust
//! (the SHA-256 pin does) and returns "?" for anything it cannot read.

use axross_printer_core::error::CertInfo;

struct Der<'a> {
    b: &'a [u8],
}

fn tlv(b: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let t = *b.first()?;
    let l0 = *b.get(1)? as usize;
    let (len, off) = if l0 < 0x80 {
        (l0, 2)
    } else {
        let n = l0 & 0x7f;
        if n == 0 || n > 3 {
            return None;
        }
        let mut v = 0usize;
        for i in 0..n {
            v = (v << 8) | *b.get(2 + i)? as usize;
        }
        (v, 2 + n)
    };
    let body = b.get(off..off.checked_add(len)?)?;
    Some((t, body, &b[off + len..]))
}

impl<'a> Der<'a> {
    fn next(&mut self) -> Option<(u8, &'a [u8])> {
        let (t, body, rest) = tlv(self.b)?;
        self.b = rest;
        Some((t, body))
    }
}

fn name_string(name: &[u8]) -> String {
    // Name = SEQUENCE OF SET OF SEQUENCE { OID, value }
    let mut cn = None;
    let mut org = None;
    let mut seq = Der { b: name };
    let mut count = 0;
    while let Some((_, set)) = seq.next() {
        count += 1;
        if count > 20 {
            break;
        }
        let mut st = Der { b: set };
        while let Some((_, atv)) = st.next() {
            let mut a = Der { b: atv };
            let (Some((_, oid)), Some((_, val))) = (a.next(), a.next()) else { continue };
            let text = String::from_utf8_lossy(val).into_owned();
            match oid {
                [0x55, 0x04, 0x03] => cn = Some(text),
                [0x55, 0x04, 0x0a] => org = Some(text),
                _ => {}
            }
        }
    }
    let s = match (cn, org) {
        (Some(c), Some(o)) => format!("{c} ({o})"),
        (Some(c), None) => c,
        (None, Some(o)) => o,
        (None, None) => "?".to_string(),
    };
    axross_printer_core::text::sanitize(&s, 120)
}

fn time_string(t: u8, v: &[u8]) -> String {
    let s = String::from_utf8_lossy(v);
    let (yy, rest) = match t {
        0x17 if s.len() >= 12 => {
            let y: u32 = s[..2].parse().unwrap_or(0);
            (if y >= 50 { 1900 + y } else { 2000 + y }, &s[2..])
        }
        0x18 if s.len() >= 14 => (s[..4].parse().unwrap_or(0), &s[4..]),
        _ => return "?".into(),
    };
    if rest.len() < 8 || !rest.bytes().take(8).all(|b| b.is_ascii_digit()) {
        return "?".into();
    }
    format!("{yy:04}-{}-{} {}:{} UTC", &rest[0..2], &rest[2..4], &rest[4..6], &rest[6..8])
}

pub fn summarize(der: &[u8], host: &str, sha256: String) -> CertInfo {
    let mut info = CertInfo {
        host: host.to_string(),
        sha256,
        subject: "?".into(),
        issuer: "?".into(),
        not_before: "?".into(),
        not_after: "?".into(),
        self_signed: false,
    };
    let parsed = (|| {
        let (_, cert, _) = tlv(der)?;
        let mut c = Der { b: cert };
        let (_, tbs) = c.next()?;
        let mut t = Der { b: tbs };
        let (mut tag, mut item) = t.next()?;
        if tag == 0xa0 {
            // explicit version
            (tag, item) = t.next()?;
        }
        let _ = (tag, item); // serial
        t.next()?; // signature algorithm
        let (_, issuer) = t.next()?;
        let (_, validity) = t.next()?;
        let (_, subject) = t.next()?;
        let mut v = Der { b: validity };
        let (t1, nb) = v.next()?;
        let (t2, na) = v.next()?;
        Some((issuer.to_vec(), subject.to_vec(), time_string(t1, nb), time_string(t2, na)))
    })();
    if let Some((issuer, subject, nb, na)) = parsed {
        info.self_signed = issuer == subject;
        info.issuer = name_string(&issuer);
        info.subject = name_string(&subject);
        info.not_before = nb;
        info.not_after = na;
    }
    info
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn garbage_is_question_marks() {
        let i = summarize(&[1, 2, 3], "h:631", "ab".repeat(32));
        assert_eq!(i.subject, "?");
        assert!(!i.self_signed);
        let _ = summarize(&[], "h", String::new());
        let _ = summarize(&[0x30, 0x84, 0xff, 0xff, 0xff, 0xff], "h", String::new());
    }

    #[test]
    fn test_certificate_fixture() {
        let der = crate::testcert::CERT_DER;
        let i = summarize(der, "x:631", "00".repeat(32));
        assert!(i.subject.contains("axross-printer-test"), "{i:?}");
        assert!(i.self_signed);
        assert!(i.not_after.ends_with("UTC"));
    }
}
