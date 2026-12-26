//! PCL 5 raster graphics, monochrome only: `ESC E`, paper size, resolution,
//! then one `ESC*b#W` row transfer per line with TIFF/PackBits compression
//! (mode 2), blank rows skipped with `ESC*b#Y`. Written from the PCL 5
//! Printer Language Technical Reference command set; UNVERIFIED on hardware.

use crate::{JobSpec, Page, PixelFormat, Result};
use axross_printer_core::job::Duplex;
use std::io::Write;

/// PCL paper size code (`ESC&l#A`) for the closest standard size.
pub fn paper_code(pt: (u32, u32)) -> u32 {
    // (code, w, h) points: executive, letter, legal, ledger, A5, A4, A3
    const T: [(u32, u32, u32); 7] =
        [(1, 522, 756), (2, 612, 792), (3, 612, 1008), (6, 792, 1224), (25, 420, 595), (26, 595, 842), (27, 842, 1191)];
    let (w, h) = if pt.0 <= pt.1 { pt } else { (pt.1, pt.0) };
    T.iter().min_by_key(|(_, tw, th)| tw.abs_diff(w) + th.abs_diff(h)).map(|t| t.0).unwrap_or(26)
}

/// PackBits of one row (no end marker).
pub fn packbits_row(row: &[u8], out: &mut Vec<u8>) {
    let mut i = 0;
    while i < row.len() {
        let mut run = 1;
        while i + run < row.len() && run < 128 && row[i + run] == row[i] {
            run += 1;
        }
        if run >= 2 {
            out.push((257 - run) as u8);
            out.push(row[i]);
            i += run;
        } else {
            let start = i;
            let mut n = 0;
            while i < row.len() && n < 128 && !(i + 1 < row.len() && row[i] == row[i + 1]) {
                i += 1;
                n += 1;
            }
            out.push((n - 1) as u8);
            out.extend_from_slice(&row[start..start + n]);
        }
    }
}

pub fn write_pcl5<W: Write>(w: &mut W, job: &JobSpec, pages: impl IntoIterator<Item = Result<Page>>) -> Result<()> {
    if job.dpi_x != job.dpi_y || ![75, 100, 150, 200, 300, 600, 1200].contains(&job.dpi_x) {
        return Err("PCL 5 raster needs 75, 100, 150, 200, 300, 600 or 1200 dpi".into());
    }
    let io = |e: std::io::Error| e.to_string();
    let mut o = Vec::new();
    o.extend_from_slice(b"\x1bE");
    o.extend_from_slice(
        format!("\x1b&l{}A\x1b&l0O\x1b&l{}X", paper_code(job.media_pt), job.copies.clamp(1, 999)).as_bytes(),
    );
    o.extend_from_slice(match job.duplex {
        Duplex::Off => b"\x1b&l0S",
        Duplex::Long => b"\x1b&l1S",
        Duplex::Short => b"\x1b&l2S",
    });
    o.extend_from_slice(format!("\x1b&u{}D\x1b*t{}R", job.dpi_x, job.dpi_x).as_bytes());
    w.write_all(&o).map_err(io)?;
    let mut comp = Vec::new();
    let mut count = 0usize;
    for p in pages {
        let p = &p?;
        count += 1;
        if p.format != PixelFormat::Mono1 {
            return Err("PCL 5 raster takes 1-bit pages (dither first)".into());
        }
        o.clear();
        o.extend_from_slice(format!("\x1b*p0X\x1b*p0Y\x1b*r{}S\x1b*r1A\x1b*b2M", p.width).as_bytes());
        w.write_all(&o).map_err(io)?;
        let mut blank = 0usize;
        for y in 0..p.height {
            let row = p.row(y);
            if row.iter().all(|b| *b == 0) {
                blank += 1;
                continue;
            }
            o.clear();
            if blank > 0 {
                o.extend_from_slice(format!("\x1b*b{blank}Y").as_bytes());
                blank = 0;
            }
            comp.clear();
            packbits_row(row, &mut comp);
            o.extend_from_slice(format!("\x1b*b{}W", comp.len()).as_bytes());
            o.extend_from_slice(&comp);
            w.write_all(&o).map_err(io)?;
        }
        w.write_all(b"\x1b*rC\x0c").map_err(io)?;
    }
    if count == 0 {
        return Err("no pages".into());
    }
    w.write_all(b"\x1bE").map_err(io)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PclPage {
    pub width: u32,
    pub rows: Vec<Vec<u8>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct PclDoc {
    pub paper: u32,
    pub copies: u32,
    pub duplex: u32,
    pub dpi: u32,
    pub pages: Vec<PclPage>,
}

fn unpackbits(src: &[u8], max: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < src.len() {
        let c = src[i];
        i += 1;
        if c < 128 {
            let n = c as usize + 1;
            out.extend_from_slice(src.get(i..i + n).ok_or("literal run truncated")?);
            i += n;
        } else if c > 128 {
            let b = *src.get(i).ok_or("repeat run truncated")?;
            i += 1;
            out.extend(std::iter::repeat_n(b, 257 - c as usize));
        }
        if out.len() > max {
            return Err("row too long".into());
        }
    }
    Ok(out)
}

/// A reader for the command subset the writer emits.
pub fn read_pcl5(b: &[u8], max_bytes: usize) -> Result<PclDoc> {
    let mut doc = PclDoc::default();
    let mut width = 0u32;
    let mut cur: Option<PclPage> = None;
    let mut pending_blank = 0usize;
    let mut i = 0;
    let mut total = 0usize;
    while i < b.len() {
        match b[i] {
            0x1b => {
                i += 1;
                let c = *b.get(i).ok_or("escape at the end")?;
                i += 1;
                if c == b'E' {
                    if let Some(p) = cur.take() {
                        doc.pages.push(p);
                    }
                    continue;
                }
                if c != b'&' && c != b'*' {
                    return Err(format!("unknown escape sequence ESC {}", c as char));
                }
                let family = c;
                // parameterised sequence(s): group char, value, terminator (lowercase = more follow)
                loop {
                    let g = *b.get(i).ok_or("sequence truncated")?;
                    i += 1;
                    let s = i;
                    while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'-') {
                        i += 1;
                    }
                    let val: i64 = std::str::from_utf8(&b[s..i]).unwrap_or("").parse().unwrap_or(0);
                    let t = *b.get(i).ok_or("sequence truncated")?;
                    i += 1;
                    let upper = t.is_ascii_uppercase();
                    match (family, g.to_ascii_lowercase(), t.to_ascii_uppercase()) {
                        (b'&', b'l', b'A') => doc.paper = val as u32,
                        (b'&', b'l', b'X') => doc.copies = val as u32,
                        (b'&', b'l', b'S') => doc.duplex = val as u32,
                        (b'&', b'l', b'O') => {}
                        (b'&', b'u', b'D') => {}
                        (b'*', b't', b'R') => doc.dpi = val as u32,
                        (b'*', b'p', b'X' | b'Y') => {}
                        (b'*', b'r', b'S') => width = val as u32,
                        (b'*', b'r', b'A') => {
                            cur = Some(PclPage { width, rows: Vec::new() });
                            pending_blank = 0;
                        }
                        (b'*', b'r', b'C') => {
                            if let Some(p) = cur.take() {
                                doc.pages.push(p);
                            }
                        }
                        (b'*', b'b', b'M') => {
                            if val != 2 {
                                return Err("only compression mode 2 is supported".into());
                            }
                        }
                        (b'*', b'b', b'Y') => pending_blank += val as usize,
                        (b'*', b'b', b'W') => {
                            let p = cur.as_mut().ok_or("row outside raster graphics")?;
                            let data = b.get(i..i + val as usize).ok_or("row data truncated")?;
                            i += val as usize;
                            let stride = (p.width as usize).div_ceil(8);
                            for _ in 0..pending_blank {
                                p.rows.push(vec![0; stride]);
                            }
                            pending_blank = 0;
                            let mut row = unpackbits(data, stride + 8)?;
                            row.resize(stride, 0);
                            total += stride;
                            if total > max_bytes {
                                return Err("page data too large".into());
                            }
                            p.rows.push(row);
                        }
                        (f, g, t) => {
                            return Err(format!("unknown command ESC {}{}{}", f as char, g as char, t as char));
                        }
                    }
                    if upper {
                        break;
                    }
                }
            }
            0x0c => {
                i += 1;
                if let Some(p) = cur.take() {
                    doc.pages.push(p);
                }
            }
            c => return Err(format!("unexpected byte 0x{c:02x} at {i}")),
        }
    }
    Ok(doc)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mono(w: u32, h: u32) -> Page {
        let stride = Page::stride_of(w, PixelFormat::Mono1);
        let mut d = vec![0u8; stride * h as usize];
        for y in 0..h as usize {
            if y % 5 == 0 {
                continue; // blank rows
            }
            for x in 0..stride {
                d[y * stride + x] = if y % 3 == 0 { 0xff } else { (x * 29 + y) as u8 };
            }
            if !w.is_multiple_of(8) {
                d[y * stride + stride - 1] &= 0xffu8 << (8 - w % 8);
            }
        }
        Page::new(w, h, PixelFormat::Mono1, d).unwrap()
    }

    #[test]
    fn codes() {
        assert_eq!(paper_code((595, 842)), 26);
        assert_eq!(paper_code((612, 792)), 2);
        assert_eq!(paper_code((612, 1008)), 3);
    }

    #[test]
    fn round_trip() {
        for (w, h) in [(1u32, 1u32), (9, 12), (300, 40), (2480, 33)] {
            let pages = vec![mono(w, h), mono(w, h)];
            let mut j = JobSpec::new(300, (595, 842), "x");
            j.copies = 2;
            j.duplex = Duplex::Short;
            let mut o = Vec::new();
            write_pcl5(&mut o, &j, crate::ok_pages(&pages)).unwrap();
            assert!(o.starts_with(b"\x1bE\x1b&l26A"));
            let d = read_pcl5(&o, 1 << 28).unwrap_or_else(|e| panic!("{w}x{h}: {e}"));
            assert_eq!((d.paper, d.copies, d.duplex, d.dpi), (26, 2, 2, 300));
            assert_eq!(d.pages.len(), 2);
            let flat: Vec<u8> = d.pages[0].rows.iter().flatten().copied().collect();
            // trailing blank rows are not sent; the reader returns fewer rows then
            assert!(flat.len() <= pages[0].data.len());
            assert_eq!(&pages[0].data[..flat.len()], &flat[..], "{w}x{h}");
            assert!(pages[0].data[flat.len()..].iter().all(|b| *b == 0));
        }
    }

    #[test]
    fn only_mono_and_known_resolutions() {
        let mut o = Vec::new();
        assert!(
            write_pcl5(
                &mut o,
                &JobSpec::new(300, (595, 842), "x"),
                crate::ok_pages(&[Page::blank(8, 8, PixelFormat::Gray8)])
            )
            .is_err()
        );
        assert!(write_pcl5(&mut o, &JobSpec::new(333, (595, 842), "x"), crate::ok_pages(&[mono(8, 8)])).is_err());
    }

    #[test]
    fn reader_survives_mutations() {
        let mut o = Vec::new();
        write_pcl5(&mut o, &JobSpec::new(300, (595, 842), "x"), crate::ok_pages(&[mono(64, 20)])).unwrap();
        let mut seed = 77u32;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        for _ in 0..20000 {
            let mut m = o.clone();
            for _ in 0..3 {
                let i = rnd() as usize % m.len();
                m[i] = rnd() as u8;
            }
            let _ = read_pcl5(&m, 1 << 20);
        }
    }
}
