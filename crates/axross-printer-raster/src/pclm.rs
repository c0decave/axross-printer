//! PCLm (the Mopria/PWG PDF subset): a PDF whose pages are strips of JPEG,
//! Flate or RunLength images drawn at 72/dpi scale. Structure follows what
//! CUPS' `pwgtopdf` writes: header `%PCLm 1.0`, per-strip image XObjects
//! `Image0..`, and a content stream with one `cm`/`Do` per strip.

use crate::{JobSpec, Page, PixelFormat, Result};
use pdf_writer::{Content, Filter, Finish, Name, Pdf, Rect, Ref};
use std::io::Write;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compression {
    Jpeg,
    Flate,
    Rle,
}

pub struct PclmOptions {
    pub strip_height: u32,
    pub compression: Compression,
    pub jpeg_quality: u8,
}

impl Default for PclmOptions {
    fn default() -> Self {
        PclmOptions { strip_height: 16, compression: Compression::Jpeg, jpeg_quality: 85 }
    }
}

fn flate(data: &[u8]) -> Vec<u8> {
    use flate2::Compression as C;
    use flate2::write::ZlibEncoder;
    let mut e = ZlibEncoder::new(Vec::new(), C::new(6));
    e.write_all(data).expect("vec write");
    e.finish().expect("vec write")
}

/// PDF RunLengthDecode (PackBits without a row structure), EOD 128.
pub fn run_length(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() / 2 + 8);
    let mut i = 0;
    while i < data.len() {
        let mut run = 1;
        while i + run < data.len() && run < 128 && data[i + run] == data[i] {
            run += 1;
        }
        if run >= 2 {
            out.push((257 - run) as u8);
            out.push(data[i]);
            i += run;
        } else {
            let start = i;
            let mut n = 0;
            while i < data.len() && n < 128 && !(i + 1 < data.len() && data[i] == data[i + 1]) {
                i += 1;
                n += 1;
            }
            if n == 0 {
                n = 1;
                i += 1;
            }
            out.push((n - 1) as u8);
            out.extend_from_slice(&data[start..start + n]);
        }
    }
    out.push(128);
    out
}

/// PWG 5102.4 / the PCLm specification: the first line is the PDF header
/// (`%PDF-1.7`), the second line identifies the profile (`%PCLm 1.0`). The
/// writer's own header (PDF line plus a binary-marker comment) is replaced by
/// these two lines, and every absolute offset of the file (the entries of the
/// cross-reference table, `startxref`) moves with it.
fn pclm_header(bytes: Vec<u8>) -> Result<Vec<u8>> {
    const NEW: &[u8] = b"%PDF-1.7\n%PCLm 1.0\n";
    // the header ends where the first object begins (objects are written in
    // the order they were added, not in numerical order)
    let at = bytes.windows(6).position(|w| w == b" 0 obj").ok_or("no object")?;
    let first = bytes[..at].iter().rposition(|&b| b == b'\n').ok_or("no header")? + 1;
    let delta = NEW.len() as i64 - first as i64;
    let xref = bytes.windows(6).rposition(|w| w == b"\nxref\n").ok_or("no cross-reference table")? + 1;
    let start = bytes.windows(10).rposition(|w| w == b"startxref\n").ok_or("no startxref")?;
    let mut out = Vec::with_capacity(bytes.len() + 16);
    out.extend_from_slice(NEW);
    out.extend_from_slice(&bytes[first..xref]);
    // the table: `0000000015 00000 n \n` entries move, the free entry stays
    let table = String::from_utf8_lossy(&bytes[xref..start]).into_owned();
    for line in table.split_inclusive('\n') {
        let b = line.as_bytes();
        if b.len() == 20 && b[10] == b' ' && b[16] == b' ' && b[17] == b'n' {
            let off: i64 = line[..10].trim().parse().map_err(|_| "bad xref entry".to_string())?;
            out.extend_from_slice(format!("{:010}{}", off + delta, &line[10..]).as_bytes());
        } else {
            out.extend_from_slice(b);
        }
    }
    let tail = String::from_utf8_lossy(&bytes[start..]).into_owned();
    let (head, rest) = tail.split_once('\n').ok_or("bad startxref")?;
    let (num, rest) = rest.split_once('\n').ok_or("bad startxref")?;
    let off: i64 = num.trim().parse().map_err(|_| "bad startxref offset".to_string())?;
    out.extend_from_slice(format!("{head}\n{}\n{rest}", off + delta).as_bytes());
    Ok(out)
}

pub fn write_pclm<W: Write>(
    w: &mut W,
    job: &JobSpec,
    pages: impl IntoIterator<Item = Result<Page>>,
    opts: &PclmOptions,
) -> Result<()> {
    if job.dpi_x != job.dpi_y || job.dpi_x == 0 {
        return Err("PCLm needs a square resolution".into());
    }
    let strip_h = opts.strip_height.clamp(1, 512);
    let mut pdf = Pdf::new();
    pdf.set_version(1, 7); // the header line is replaced below
    let mut next = 1i32;
    let mut alloc = || {
        let r = Ref::new(next);
        next += 1;
        r
    };
    let catalog = alloc();
    let tree = alloc();
    let mut page_refs = Vec::new();
    for page in pages {
        let page = &page?;
        let gray = match page.format {
            PixelFormat::Rgb8 => false,
            PixelFormat::Gray8 => true,
            PixelFormat::Mono1 => return Err("PCLm needs gray or colour pixels".into()),
        };
        let comps = if gray { 1usize } else { 3 };
        let page_ref = alloc();
        let content_ref = alloc();
        let nstrips = page.height.div_ceil(strip_h);
        let width_digits = (nstrips.max(1) - 1).to_string().len().max(1);
        let mut strips = Vec::new();
        let mut content = Content::new();
        content.transform([72.0 / job.dpi_x as f32, 0.0, 0.0, 72.0 / job.dpi_x as f32, 0.0, 0.0]);
        let mut y_anchor = page.height;
        for s in 0..nstrips {
            let y0 = s * strip_h;
            let h = strip_h.min(page.height - y0);
            y_anchor -= h;
            let raw = &page.data[y0 as usize * page.stride()..(y0 + h) as usize * page.stride()];
            let (bytes, filter) = match opts.compression {
                Compression::Jpeg => {
                    let mut buf = Vec::new();
                    let ct = if gray { jpeg_encoder::ColorType::Luma } else { jpeg_encoder::ColorType::Rgb };
                    jpeg_encoder::Encoder::new(&mut buf, opts.jpeg_quality)
                        .encode(raw, page.width as u16, h as u16, ct)
                        .map_err(|e| format!("JPEG: {e}"))?;
                    (buf, Filter::DctDecode)
                }
                Compression::Flate => (flate(raw), Filter::FlateDecode),
                Compression::Rle => (run_length(raw), Filter::RunLengthDecode),
            };
            let name = format!("Image{:0w$}", s, w = width_digits);
            let r = alloc();
            let mut img = pdf.image_xobject(r, &bytes);
            img.filter(filter);
            img.width(page.width as i32);
            img.height(h as i32);
            if gray {
                img.color_space().device_gray();
            } else {
                img.color_space().device_rgb();
            }
            img.bits_per_component(8);
            img.finish();
            let _ = comps;
            strips.push((name.clone(), r));
            content.save_state();
            content.transform([page.width as f32, 0.0, 0.0, h as f32, 0.0, y_anchor as f32]);
            content.x_object(Name(name.as_bytes()));
            content.restore_state();
        }
        pdf.stream(content_ref, &content.finish());
        let mut p = pdf.page(page_ref);
        p.parent(tree);
        p.media_box(Rect::new(0.0, 0.0, job.media_pt.0 as f32, job.media_pt.1 as f32));
        p.contents(content_ref);
        let mut res = p.resources();
        let mut xo = res.x_objects();
        for (n, r) in &strips {
            xo.pair(Name(n.as_bytes()), *r);
        }
        xo.finish();
        res.finish();
        p.finish();
        page_refs.push(page_ref);
    }
    if page_refs.is_empty() {
        return Err("no pages".into());
    }
    pdf.catalog(catalog).pages(tree);
    pdf.pages(tree).kids(page_refs.iter().copied()).count(page_refs.len() as i32);
    let bytes = pclm_header(pdf.finish())?;
    w.write_all(&bytes).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rle_decode(b: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < b.len() {
            let c = b[i];
            i += 1;
            match c {
                128 => break,
                0..=127 => {
                    out.extend_from_slice(&b[i..i + c as usize + 1]);
                    i += c as usize + 1;
                }
                _ => {
                    out.extend(std::iter::repeat_n(b[i], 257 - c as usize));
                    i += 1;
                }
            }
        }
        out
    }

    #[test]
    fn run_length_round_trips() {
        let mut seed = 11u32;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        for _ in 0..300 {
            let n = rnd() as usize % 600;
            let d: Vec<u8> = (0..n).map(|_| if rnd() % 3 == 0 { rnd() as u8 } else { 7 }).collect();
            assert_eq!(rle_decode(&run_length(&d)), d);
        }
        assert_eq!(rle_decode(&run_length(&[])), Vec::<u8>::new());
    }

    fn page(w: u32, h: u32, f: PixelFormat) -> Page {
        let n = Page::stride_of(w, f) * h as usize;
        Page::new(w, h, f, (0..n).map(|i| (i * 7 % 256) as u8).collect()).unwrap()
    }

    #[test]
    fn structure_of_the_pdf() {
        for comp in [Compression::Jpeg, Compression::Flate, Compression::Rle] {
            let job = JobSpec::new(300, (595, 842), "iso_a4_210x297mm");
            let mut out = Vec::new();
            write_pclm(
                &mut out,
                &job,
                crate::ok_pages(&[page(64, 40, PixelFormat::Rgb8), page(64, 17, PixelFormat::Gray8)]),
                &PclmOptions { strip_height: 16, compression: comp, jpeg_quality: 80 },
            )
            .unwrap();
            assert!(out.starts_with(b"%PDF-1.7\n%PCLm 1.0\n"), "{:?}", &out[..30]);
            assert!(
                out[20..].starts_with(b"3 0 obj")
                    || out[20..].starts_with(b"4 0 obj")
                    || out[20..].windows(6).take(40).any(|w| w == b" 0 obj")
            );
            check_xref(&out);
            let s = String::from_utf8_lossy(&out);
            assert_eq!(
                s.matches("/Type /Page\n").count()
                    + s.matches("/Type /Page ").count()
                    + s.matches("/Type /Page>>").count(),
                2,
                "{comp:?}"
            );
            // 40 rows = 3 strips of 16,16,8; 17 rows = 2 strips of 16,1
            assert_eq!(s.matches("/Subtype /Image").count(), 5, "{comp:?}");
            match comp {
                Compression::Jpeg => assert_eq!(s.matches("/DCTDecode").count(), 5),
                Compression::Flate => assert_eq!(s.matches("/FlateDecode").count(), 5),
                Compression::Rle => assert_eq!(s.matches("/RunLengthDecode").count(), 5),
            }
            assert!(s.contains("/Image0 Do") && s.contains("/Image2 Do"));
            assert!(s.contains("/MediaBox [0 0 595 842]"));
            assert!(s.contains("0.24 0 0 0.24 0 0 cm"), "72/300 scale");
        }
    }

    /// Every in-use entry of the cross-reference table points at `N 0 obj`,
    /// and `startxref` points at the table.
    fn check_xref(pdf: &[u8]) {
        let find_last = |n: &[u8]| pdf.windows(n.len()).rposition(|w| w == n).unwrap();
        let sx = find_last(b"startxref\n");
        let tail = std::str::from_utf8(&pdf[sx + 10..]).unwrap();
        let off: usize = tail.lines().next().unwrap().trim().parse().unwrap();
        assert_eq!(&pdf[off..off + 5], b"xref\n", "startxref");
        let table = std::str::from_utf8(&pdf[off + 5..sx]).unwrap();
        let mut lines = table.lines();
        let n: usize = lines.next().unwrap().split(' ').nth(1).unwrap().parse().unwrap();
        for (num, line) in lines.take(n).enumerate() {
            if line.ends_with(" n") || line.ends_with(" n ") {
                let o: usize = line[..10].parse().unwrap_or_else(|_| panic!("{line:?}"));
                let want = format!("{num} 0 obj");
                assert_eq!(&pdf[o..o + want.len()], want.as_bytes(), "object {num} at {o}");
            }
        }
    }

    #[test]
    fn refuses_what_it_cannot_write() {
        let job = JobSpec::new(300, (595, 842), "x");
        let mut o = Vec::new();
        assert!(write_pclm(&mut o, &job, crate::ok_pages(&[]), &PclmOptions::default()).is_err());
        assert!(
            write_pclm(&mut o, &job, crate::ok_pages(&[page(8, 8, PixelFormat::Mono1)]), &PclmOptions::default())
                .is_err()
        );
    }
}
