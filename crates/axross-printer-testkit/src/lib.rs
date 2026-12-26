//! Fake printers on loopback for the tests: an IPP printer (plain and TLS,
//! with fixtures and failure modes), a raw 9100 listener with PJL answers,
//! and an LPD listener. Test code only: the product has no listening sockets.
#![forbid(unsafe_code)]

pub mod fake9100;
pub mod fakeipp;
pub mod fakelpd;

pub const CERT1: &[u8] = include_bytes!("../fixtures/cert1.der");
pub const KEY1: &[u8] = include_bytes!("../fixtures/key1.der");
pub const CERT2: &[u8] = include_bytes!("../fixtures/cert2.der");
pub const KEY2: &[u8] = include_bytes!("../fixtures/key2.der");

/// A tiny PDF with `pages` pages (used as a document in tests).
pub fn sample_pdf(pages: usize) -> Vec<u8> {
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offs = Vec::new();
    let mut obj = |out: &mut Vec<u8>, s: String| {
        offs.push(out.len());
        out.extend_from_slice(s.as_bytes());
    };
    obj(&mut out, "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".into());
    let kids: Vec<String> = (0..pages).map(|i| format!("{} 0 R", 4 + i * 2)).collect();
    obj(&mut out, format!("2 0 obj\n<< /Type /Pages /Kids [{}] /Count {pages} >>\nendobj\n", kids.join(" ")));
    obj(&mut out, "3 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n".into());
    for i in 0..pages {
        let content = format!("BT /F1 36 Tf 72 700 Td (Page {} of {pages}) Tj ET 0.2 0.4 0.8 rg 72 500 300 100 re f", i + 1);
        obj(&mut out, format!("{} 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 3 0 R >> >> /Contents {} 0 R >>\nendobj\n", 4 + i * 2, 5 + i * 2));
        obj(&mut out, format!("{} 0 obj\n<< /Length {} >>\nstream\n{content}\nendstream\nendobj\n", 5 + i * 2, content.len()));
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", offs.len() + 1).as_bytes());
    for o in &offs {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", offs.len() + 1).as_bytes());
    out
}
