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
        let content =
            format!("BT /F1 36 Tf 72 700 Td (Page {} of {pages}) Tj ET 0.2 0.4 0.8 rg 72 500 300 100 re f", i + 1);
        obj(
            &mut out,
            format!(
                "{} 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 3 0 R >> >> /Contents {} 0 R >>\nendobj\n",
                4 + i * 2,
                5 + i * 2
            ),
        );
        obj(
            &mut out,
            format!("{} 0 obj\n<< /Length {} >>\nstream\n{content}\nendstream\nendobj\n", 5 + i * 2, content.len()),
        );
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", offs.len() + 1).as_bytes());
    for o in &offs {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", offs.len() + 1).as_bytes(),
    );
    out
}

/// A one-page A4 "report" PDF (title, text, a bar chart) for screenshots.
pub fn report_pdf() -> Vec<u8> {
    let mut c = String::new();
    // header band
    c.push_str("0.10 0.14 0.20 rg 0 762 595 80 re f\n");
    c.push_str("BT /F2 26 Tf 1 1 1 rg 48 792 Td (Quarterly report) Tj ET\n");
    c.push_str("BT /F1 11 Tf 0.62 0.74 0.86 rg 48 774 Td (Operations   Q4 2026   internal) Tj ET\n");
    c.push_str("BT /F2 15 Tf 0.10 0.14 0.20 rg 48 720 Td (Summary) Tj ET\n");
    let lines = [
        "Throughput rose in every region while the cost per unit fell for the",
        "third quarter in a row. The new sorting line in the north warehouse",
        "reached its target rate in week six, two weeks ahead of the plan.",
        "",
        "Open items: the label printers on the east dock still need a firmware",
        "update, and the returns desk asks for a second duplex unit.",
    ];
    for (i, l) in lines.iter().enumerate() {
        c.push_str(&format!("BT /F1 11 Tf 0.15 0.17 0.20 rg 48 {} Td ({}) Tj ET\n", 696 - i * 15, l));
    }
    // chart
    c.push_str("BT /F2 15 Tf 0.10 0.14 0.20 rg 48 580 Td (Units per week) Tj ET\n");
    let bars = [
        (120.0, "0.24 0.52 0.86"),
        (150.0, "0.24 0.52 0.86"),
        (140.0, "0.24 0.52 0.86"),
        (185.0, "0.97 0.72 0.24"),
        (210.0, "0.97 0.72 0.24"),
        (235.0, "0.38 0.80 0.49"),
    ];
    for (i, (h, col)) in bars.iter().enumerate() {
        c.push_str(&format!("{col} rg {} {} 56 {} re f\n", 60 + i * 80, 340, h));
        c.push_str(&format!("BT /F1 9 Tf 0.35 0.37 0.40 rg {} 326 Td (W{}) Tj ET\n", 78 + i * 80, i + 1));
    }
    c.push_str("0.8 0.82 0.85 RG 0.6 w 48 340 m 548 340 l S\n");
    for (i, l) in ["Region", "Units", "Share"].iter().enumerate() {
        c.push_str(&format!("BT /F2 10 Tf 0.10 0.14 0.20 rg {} 290 Td ({l}) Tj ET\n", 48 + i * 160));
    }
    for (r, row) in
        [["North", "12 480", "38 %"], ["South", "9 120", "28 %"], ["East", "6 905", "21 %"], ["West", "4 110", "13 %"]]
            .iter()
            .enumerate()
    {
        for (i, v) in row.iter().enumerate() {
            c.push_str(&format!("BT /F1 10 Tf 0.15 0.17 0.20 rg {} {} Td ({v}) Tj ET\n", 48 + i * 160, 272 - r * 16));
        }
    }
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offs = Vec::new();
    let mut obj = |out: &mut Vec<u8>, s: String| {
        offs.push(out.len());
        out.extend_from_slice(s.as_bytes());
    };
    obj(&mut out, "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".into());
    obj(&mut out, "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".into());
    obj(&mut out, "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 4 0 R /F2 5 0 R >> >> /Contents 6 0 R >>\nendobj\n".into());
    obj(&mut out, "4 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n".into());
    obj(&mut out, "5 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold >>\nendobj\n".into());
    obj(&mut out, format!("6 0 obj\n<< /Length {} >>\nstream\n{c}endstream\nendobj\n", c.len()));
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", offs.len() + 1).as_bytes());
    for o in &offs {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", offs.len() + 1).as_bytes(),
    );
    out
}
