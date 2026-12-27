//! PostScript level 2 image output: DSC comments, `setpagedevice` for the
//! page size, copies and duplex, and one `image` per page with an
//! `ASCII85Decode` + `RunLengthDecode` data source (both level 2). Written
//! from the PostScript Language Reference; UNVERIFIED on hardware.
//!
//! The end of the image data: `image` reads exactly width x height x depth
//! bytes from its DataSource and stops. What is left in the stream of a filter
//! on `currentfile` (the pad of the last ASCII85 group, the `~>`, and with a
//! RunLength filter its EOD byte) would then be read by the interpreter as
//! PostScript: a `syntaxerror`, or garbage on paper, on interpreters that do
//! not resynchronise by themselves. The PLRM (3rd ed., `flushfile`: an input
//! file is read and discarded up to its end-of-data) gives the way, and cairo's
//! PostScript surface (`src/cairo-ps-surface.c`, which has the same shape: an
//! `ASCII85Decode` filter on `currentfile` bound to a name, a second filter on
//! it as the `DataSource`, and after the image
//! `/cairo_flush_ascii85_file { cairo_ascii85_file status { cairo_ascii85_file flushfile } if } def`)
//! does exactly that: the outer ASCII85 filter is flushed through its `~>`
//! after every image, `status` guarding the case that the filter was closed
//! already. The flush has to run BEFORE the interpreter reads the next token
//! from the stream (which would be the left-over of the filter), so the image
//! and the flush are in one procedure that is run with `exec`: its tokens are
//! read before it runs. Each page does `{ << ... >> image axa status { axa
//! flushfile } if } exec`, then the data.
//! The PLRM itself could not be fetched from this sandbox; the cairo source
//! was read. UNVERIFIED against an interpreter or a printer.

use crate::pclm::run_length;
use crate::{JobSpec, Page, PixelFormat, Result};
use axross_printer_core::job::Duplex;
use std::io::Write;

pub fn ascii85(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len() * 5 / 4 + 16);
    let mut line = 0;
    let mut push = |out: &mut String, c: char| {
        out.push(c);
        line += 1;
        if line >= 72 {
            out.push('\n');
            line = 0;
        }
    };
    for chunk in data.chunks(4) {
        let mut v = 0u32;
        for (i, b) in chunk.iter().enumerate() {
            v |= (*b as u32) << (24 - 8 * i);
        }
        if chunk.len() == 4 && v == 0 {
            push(&mut out, 'z');
            continue;
        }
        let mut d = [0u8; 5];
        let mut x = v;
        for i in (0..5).rev() {
            d[i] = (x % 85) as u8 + b'!';
            x /= 85;
        }
        for &c in &d[..chunk.len() + 1] {
            push(&mut out, c as char);
        }
    }
    out.push_str("~>\n");
    out
}

pub fn unascii85(s: &str, max: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut group = [0u8; 5];
    let mut n = 0;
    for c in s.bytes() {
        match c {
            b'~' => break,
            b' ' | b'\n' | b'\r' | b'\t' => {}
            b'z' if n == 0 => out.extend_from_slice(&[0; 4]),
            b'!'..=b'u' => {
                group[n] = c - b'!';
                n += 1;
                if n == 5 {
                    let v = group.iter().fold(0u64, |a, &d| a * 85 + d as u64);
                    out.extend_from_slice(&(u32::try_from(v).map_err(|_| "ASCII85 group overflows")?).to_be_bytes());
                    n = 0;
                }
            }
            _ => return Err(format!("bad ASCII85 byte 0x{c:02x}")),
        }
        if out.len() > max {
            return Err("ASCII85 data too long".into());
        }
    }
    if n > 0 {
        if n == 1 {
            return Err("ASCII85 ends with a single digit".into());
        }
        for g in group.iter_mut().skip(n) {
            *g = 84;
        }
        let v = group.iter().fold(0u64, |a, &d| a * 85 + d as u64);
        let b = (v as u32).to_be_bytes();
        out.extend_from_slice(&b[..n - 1]);
    }
    Ok(out)
}

pub fn write_ps<W: Write>(
    w: &mut W,
    job: &JobSpec,
    total: usize,
    pages: impl IntoIterator<Item = Result<Page>>,
) -> Result<()> {
    if total == 0 {
        return Err(t!("err.raster.no_pages"));
    }
    let io = |e: std::io::Error| e.to_string();
    let mut head = String::new();
    head.push_str("%!PS-Adobe-3.0\n%%Creator: axross-printer\n");
    head.push_str(&format!(
        "%%Pages: {}\n%%DocumentMedia: {} {} {} 0 () ()\n%%EndComments\n",
        total,
        crate::ps::media_token(&job.media_name),
        job.media_pt.0,
        job.media_pt.1
    ));
    w.write_all(head.as_bytes()).map_err(io)?;
    for (i, p) in pages.into_iter().enumerate() {
        let p = &p?;
        let (cs, bits, decode, comps) = match p.format {
            PixelFormat::Rgb8 => ("DeviceRGB", 8, "[0 1 0 1 0 1]", 3),
            PixelFormat::Gray8 => ("DeviceGray", 8, "[0 1]", 1),
            PixelFormat::Mono1 => ("DeviceGray", 1, "[1 0]", 1),
        };
        let _ = comps;
        let duplex = match job.duplex {
            Duplex::Off => "/Duplex false".to_string(),
            Duplex::Long => "/Duplex true /Tumble false".to_string(),
            Duplex::Short => "/Duplex true /Tumble true".to_string(),
        };
        let mut s = String::new();
        s.push_str(&format!("%%Page: {} {}\n%%BeginPageSetup\n", i + 1, i + 1));
        s.push_str(&format!(
            "<< /PageSize [{} {}] /NumCopies {} {} >> setpagedevice\n%%EndPageSetup\n",
            job.media_pt.0,
            job.media_pt.1,
            job.copies.clamp(1, 999),
            duplex
        ));
        s.push_str(&format!(
            "gsave\n{} {} scale\n/{} setcolorspace\n/axa currentfile /ASCII85Decode filter def\n{{ << /ImageType 1 /Width {} /Height {} /BitsPerComponent {} /Decode {} /ImageMatrix [{} 0 0 -{} 0 {}]\n   /DataSource axa /RunLengthDecode filter /Interpolate false >> image axa status {{ axa flushfile }} if }} exec\n",
            job.media_pt.0, job.media_pt.1, cs, p.width, p.height, bits, decode, p.width, p.height, p.height
        ));
        w.write_all(s.as_bytes()).map_err(io)?;
        let packed = run_length(&p.data);
        w.write_all(ascii85(&packed).as_bytes()).map_err(io)?;
        // the flush ran inside the procedure, so the stream is behind the `~>`
        w.write_all(b"grestore\nshowpage\n").map_err(io)?;
    }
    w.write_all(b"%%EOF\n").map_err(io)
}

fn media_token(name: &str) -> String {
    name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').collect::<String>()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PsPage {
    pub width: u32,
    pub height: u32,
    pub bits: u32,
    pub rgb: bool,
    pub data: Vec<u8>,
}

/// A reader for what the writer produces.
pub fn read_ps(b: &[u8], max_bytes: usize) -> Result<Vec<PsPage>> {
    let s = String::from_utf8_lossy(b);
    if !s.starts_with("%!PS-Adobe-3.0") {
        return Err("not PostScript".into());
    }
    let mut pages = Vec::new();
    let mut rest: &str = &s;
    while let Some(i) = rest.find("<< /ImageType 1") {
        rest = &rest[i..];
        let dict_end = rest.find(">> image ").ok_or("image dictionary not closed")?;
        let dict = &rest[..dict_end];
        let num = |key: &str| -> Result<u32> {
            let k = dict.find(key).ok_or(format!("{key} missing"))?;
            dict[k + key.len()..]
                .trim_start()
                .split(|c: char| !c.is_ascii_digit())
                .next()
                .unwrap_or("")
                .parse()
                .map_err(|_| format!("bad {key}"))
        };
        let (width, height, bits) = (num("/Width")?, num("/Height")?, num("/BitsPerComponent")?);
        let before = &s[..s.len() - rest.len()];
        let rgb = before.rsplit("/DeviceG").next().is_some()
            && before.rfind("/DeviceRGB").is_some_and(|r| before.rfind("/DeviceGray").is_none_or(|g| r > g));
        let data_start =
            dict_end + rest[dict_end..].find("exec\n").ok_or("image procedure not closed")? + "exec\n".len();
        let end = rest[data_start..].find("~>").ok_or("no ASCII85 end marker")? + data_start + 2;
        let raw = unascii85(&rest[data_start..end], max_bytes)?;
        let data = decode_run_length(&raw, max_bytes)?;
        pages.push(PsPage { width, height, bits, rgb, data });
        rest = &rest[end..];
        if pages.len() > 10_000 {
            return Err(t!("err.raster.too_many_pages"));
        }
    }
    Ok(pages)
}

fn decode_run_length(b: &[u8], max: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        i += 1;
        match c {
            128 => return Ok(out),
            0..=127 => {
                out.extend_from_slice(b.get(i..i + c as usize + 1).ok_or("literal run truncated")?);
                i += c as usize + 1;
            }
            _ => {
                let v = *b.get(i).ok_or("repeat run truncated")?;
                i += 1;
                out.extend(std::iter::repeat_n(v, 257 - c as usize));
            }
        }
        if out.len() > max {
            return Err("data too long".into());
        }
    }
    Err("RunLength data has no end marker".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii85_known_vectors() {
        assert_eq!(ascii85(b"Man "), "9jqo^~>\n");
        assert_eq!(ascii85(&[0, 0, 0, 0]), "z~>\n");
        assert_eq!(unascii85("9jqo^~>", 100).unwrap(), b"Man ");
        for n in 0..40 {
            let d: Vec<u8> = (0..n).map(|i| (i * 31 % 256) as u8).collect();
            assert_eq!(unascii85(&ascii85(&d), 1000).unwrap(), d, "len {n}");
        }
        assert!(unascii85("\u{7f}", 10).is_err());
    }

    fn page(w: u32, h: u32, f: PixelFormat) -> Page {
        let n = Page::stride_of(w, f) * h as usize;
        Page::new(w, h, f, (0..n).map(|i| if i % 50 < 20 { 255 } else { (i * 7 % 256) as u8 }).collect()).unwrap()
    }

    #[test]
    fn round_trip() {
        for f in [PixelFormat::Gray8, PixelFormat::Rgb8, PixelFormat::Mono1] {
            let pages = vec![page(37, 11, f), page(8, 8, f)];
            let mut j = JobSpec::new(300, (595, 842), "iso_a4_210x297mm");
            j.copies = 2;
            j.duplex = Duplex::Short;
            let mut o = Vec::new();
            write_ps(&mut o, &j, pages.len(), crate::ok_pages(&pages)).unwrap();
            let s = String::from_utf8_lossy(&o);
            assert!(s.starts_with("%!PS-Adobe-3.0\n"));
            assert!(s.contains("%%Pages: 2") && s.contains("/NumCopies 2 /Duplex true /Tumble true"));
            assert!(s.contains("/PageSize [595 842]"));
            // the ASCII85 filter is drained INSIDE the procedure that runs the image (its tokens are
            // read before it runs), so no RunLength EOD or ~> is left for the interpreter to read
            assert!(
                s.contains(">> image axa status { axa flushfile } if } exec\n")
                    && s.contains("~>\ngrestore\nshowpage\n")
            );
            assert_eq!(s.matches("flushfile").count(), 2);
            let dec = read_ps(&o, 1 << 24).unwrap();
            assert_eq!(dec.len(), 2);
            assert_eq!(dec[0].data, pages[0].data, "{f:?}");
            assert_eq!(dec[0].rgb, f == PixelFormat::Rgb8);
            assert_eq!(dec[0].bits, if f == PixelFormat::Mono1 { 1 } else { 8 });
        }
    }

    #[test]
    fn reader_survives_mutations() {
        let mut o = Vec::new();
        write_ps(&mut o, &JobSpec::new(300, (595, 842), "x"), 1, crate::ok_pages(&[page(16, 16, PixelFormat::Gray8)]))
            .unwrap();
        let mut seed = 5u32;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        for _ in 0..5000 {
            let mut m = o.clone();
            for _ in 0..3 {
                let i = rnd() as usize % m.len();
                m[i] = rnd() as u8;
            }
            let _ = read_ps(&m, 1 << 20);
        }
    }
}
