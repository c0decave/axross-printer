//! Memory guards for PDFs, applied BEFORE hayro decodes anything.
//!
//! hayro allocates what a document declares: an image of 30000 x 30000 pixels
//! is 4 GiB of RGBA, a Flate stream inflates into a `Vec` that doubles until
//! it fits. An allocation failure in Rust aborts the whole process (it cannot
//! be caught), so the only safe answer is to never ask for such a size:
//!
//! 1. [`scan_streams`] walks every `stream ... endstream` of the raw file and
//!    counts what a Flate (or LZW, run-length) stream would inflate to, without
//!    keeping it; a stream over the limit refuses the document. This runs
//!    before the PDF is parsed (an object stream can be a bomb too). It also
//!    looks for inline images (`BI /W n /H n ... ID`) and checks their size.
//! 2. [`check_images`] goes through the parsed objects and checks every image
//!    dictionary: width x height x components x bits, plus the RGBA bitmap the
//!    renderer makes of it, against the budget.
//!
//! A refused document is refused as a whole with a message that names the
//! image: hayro cannot draw a placeholder for one image of a page, and a
//! document that cannot be drawn within the budget is better refused than
//! half drawn. The caller keeps the original bytes: a PDF the printer takes
//! natively never needs to be rendered.

use axross_printer_core::{Error, Result};
use std::io::Read;

/// What one document may cost in memory.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// One image: its decoded samples plus the RGBA bitmap made of it.
    pub max_image_bytes: u64,
    /// One stream after decompression (a stream is not kept: it is counted).
    pub max_stream_bytes: u64,
}

impl Limits {
    /// The sum of all streams may be this many times `max_stream_bytes`.
    const TOTAL_FACTOR: u64 = 8;
}

fn mib(n: u64) -> u64 {
    n.div_ceil(1 << 20)
}

fn too_big(what: String) -> Error {
    Error::Conversion(format!("{what}: not rendered (use a printer that takes PDF itself, or a smaller file)"))
}

fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || from >= hay.len() {
        return None;
    }
    let first = needle[0];
    let mut i = from;
    while let Some(p) = hay[i..].iter().position(|b| *b == first) {
        let at = i + p;
        if hay.len() - at < needle.len() {
            return None;
        }
        if &hay[at..at + needle.len()] == needle {
            return Some(at);
        }
        i = at + 1;
    }
    None
}

fn rfind(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).rposition(|w| w == needle)
}

fn ascii_a85(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let (mut grp, mut n) = ([0u32; 5], 0usize);
    let flush = |grp: &[u32; 5], n: usize, out: &mut Vec<u8>| {
        if n < 2 {
            return;
        }
        let mut v: u64 = 0;
        for (i, g) in grp.iter().enumerate() {
            v = v * 85 + if i < n { u64::from(*g) } else { 84 };
        }
        let b = (v as u32).to_be_bytes();
        out.extend_from_slice(&b[..n - 1]);
    };
    for &c in data {
        match c {
            b'~' => break,
            b'z' if n == 0 => out.extend_from_slice(&[0; 4]),
            b'!'..=b'u' => {
                grp[n] = u32::from(c - b'!');
                n += 1;
                if n == 5 {
                    flush(&grp, 5, &mut out);
                    n = 0;
                }
            }
            _ => {}
        }
    }
    flush(&grp, n, &mut out);
    out
}

fn ascii_hex(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() / 2);
    let mut hi = None;
    for &c in data {
        let v = match c {
            b'0'..=b'9' => c - b'0',
            b'a'..=b'f' => c - b'a' + 10,
            b'A'..=b'F' => c - b'A' + 10,
            b'>' => break,
            _ => continue,
        };
        match hi.take() {
            None => hi = Some(v),
            Some(h) => out.push(h << 4 | v),
        }
    }
    if let Some(h) = hi {
        out.push(h << 4);
    }
    out
}

/// How many bytes a zlib (or raw deflate) stream inflates to, counted up to
/// `cap + 1`; the output is looked at for inline images and thrown away.
fn inflate_count(data: &[u8], cap: u64, lim: &Limits, stop: &dyn Fn() -> bool) -> Result<u64> {
    let try_one = |zlib: bool| -> Result<u64> {
        let mut rd: Box<dyn Read + '_> = if zlib {
            Box::new(flate2::read::ZlibDecoder::new(data))
        } else {
            Box::new(flate2::read::DeflateDecoder::new(data))
        };
        let mut buf = vec![0u8; 64 << 10];
        let mut acc: Vec<u8> = Vec::new();
        let mut total = 0u64;
        loop {
            if stop() {
                return Err(Error::Cancelled);
            }
            let n = match rd.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            total += n as u64;
            if total > cap {
                return Ok(total);
            }
            acc.extend_from_slice(&buf[..n]);
            inline_images(&mut acc, false, lim)?;
        }
        inline_images(&mut acc, true, lim)?;
        Ok(total)
    };
    let n = try_one(true)?;
    if n == 0 { try_one(false) } else { Ok(n) }
}

const LOOKAHEAD: usize = 400;

/// Check the inline images found in `acc` (content stream bytes); consumes
/// what has been looked at, keeping a tail so that a header split across two
/// reads is still seen.
fn inline_images(acc: &mut Vec<u8>, last: bool, lim: &Limits) -> Result<()> {
    let end = if last { acc.len() } else { acc.len().saturating_sub(LOOKAHEAD) };
    let mut i = 0;
    while let Some(p) = find(&acc[..acc.len().min(end + 2)], b"BI", i) {
        i = p + 2;
        let ws_before = p == 0 || acc[p - 1].is_ascii_whitespace();
        let ws_after = acc.get(p + 2).is_some_and(|c| c.is_ascii_whitespace());
        if !(ws_before && ws_after) {
            continue;
        }
        let head = &acc[p + 2..(p + 2 + LOOKAHEAD).min(acc.len())];
        let stop_at = find(head, b"ID", 0).unwrap_or(head.len());
        if let Some((w, h, comps, bpc)) = parse_inline_header(&head[..stop_at]) {
            let bytes = image_cost(w, h, comps, bpc);
            if bytes > u128::from(lim.max_image_bytes) {
                return Err(too_big(format!(
                    "the PDF holds an inline image of {w} x {h} pixels (about {} MiB when decoded, the limit is {} MiB)",
                    mib(bytes.min(u128::from(u64::MAX)) as u64),
                    mib(lim.max_image_bytes)
                )));
            }
        }
    }
    acc.drain(..end.min(acc.len()));
    Ok(())
}

fn parse_inline_header(h: &[u8]) -> Option<(u64, u64, u64, u64)> {
    // tokens: /Key value ... (names start with '/', values are numbers or names)
    let text = String::from_utf8_lossy(h);
    let toks: Vec<&str> =
        text.split(|c: char| c.is_ascii_whitespace() || c == '[' || c == ']').filter(|t| !t.is_empty()).collect();
    let (mut w, mut hh, mut bpc, mut comps, mut mask) = (None, None, 8u64, 4u64, false);
    let mut k = 0;
    while k + 1 < toks.len() {
        let key = toks[k].trim_start_matches('/');
        let val = toks[k + 1];
        match key {
            "W" | "Width" => w = val.parse::<u64>().ok(),
            "H" | "Height" => hh = val.parse::<u64>().ok(),
            "BPC" | "BitsPerComponent" => bpc = val.parse::<u64>().unwrap_or(8),
            "IM" | "ImageMask" => mask = val == "true",
            "CS" | "ColorSpace" => comps = components_of_name(val.trim_start_matches('/')),
            _ => {}
        }
        k += 1;
    }
    let (w, hh) = (w?, hh?);
    Some(if mask { (w, hh, 1, 1) } else { (w, hh, comps, bpc.clamp(1, 16)) })
}

fn components_of_name(n: &str) -> u64 {
    match n {
        "DeviceGray" | "G" | "CalGray" | "Indexed" | "I" | "Separation" | "Pattern" => 1,
        "DeviceRGB" | "RGB" | "CalRGB" | "Lab" => 3,
        _ => 4,
    }
}

/// Decoded samples plus the RGBA bitmap, in bytes.
fn image_cost(w: u64, h: u64, comps: u64, bpc: u64) -> u128 {
    let row = (u128::from(w) * u128::from(comps) * u128::from(bpc)).div_ceil(8);
    row * u128::from(h) + u128::from(w) * u128::from(h) * 4
}

/// Walk the raw `stream` bodies of a PDF file (see the module comment).
pub fn scan_streams(pdf: &[u8], lim: &Limits, stop: &dyn Fn() -> bool) -> Result<()> {
    let mut at = 0usize;
    let mut total = 0u64;
    let budget_total = lim.max_stream_bytes.saturating_mul(Limits::TOTAL_FACTOR);
    while let Some(p) = find(pdf, b"stream", at) {
        at = p + 6;
        if stop() {
            return Err(Error::Cancelled);
        }
        // `endstream` also contains the word
        if p >= 3 && &pdf[p - 3..p] == b"end" {
            continue;
        }
        // the keyword follows a dictionary and is followed by an end of line
        let before = pdf[..p].iter().rposition(|c| !c.is_ascii_whitespace());
        if !before.is_some_and(|b| b >= 1 && &pdf[b - 1..=b] == b">>") {
            continue;
        }
        let mut body = p + 6;
        if pdf.get(body) == Some(&b'\r') {
            body += 1;
        }
        if pdf.get(body) == Some(&b'\n') {
            body += 1;
        }
        let end = find(pdf, b"endstream", body).unwrap_or(pdf.len());
        at = end.max(at);
        let win = &pdf[p.saturating_sub(4096)..p];
        let dict = match rfind(win, b" obj") {
            Some(o) => &win[o + 4..],
            None => win,
        };
        let data = &pdf[body..end];
        let pos = |n: &[u8]| find(dict, n, 0);
        let flate = pos(b"FlateDecode");
        let a85 = pos(b"ASCII85Decode");
        let hex = pos(b"ASCIIHexDecode");
        let first_ascii_before_flate = match (flate, a85.or(hex)) {
            (Some(f), Some(a)) => a < f,
            _ => false,
        };
        if flate.is_some() {
            let decoded;
            let input: &[u8] = if first_ascii_before_flate {
                decoded = if a85.is_some() { ascii_a85(data) } else { ascii_hex(data) };
                &decoded
            } else {
                data
            };
            let n = inflate_count(input, lim.max_stream_bytes, lim, stop)?;
            if n > lim.max_stream_bytes {
                return Err(too_big(format!(
                    "the PDF holds a compressed stream that expands to more than {} MiB",
                    mib(lim.max_stream_bytes)
                )));
            }
            total += n;
        } else if pos(b"LZWDecode").is_some() || pos(b"RunLengthDecode").is_some() {
            // not decoded here: the worst case is a fixed multiple of the input
            let ratio = if pos(b"LZWDecode").is_some() { 2800u64 } else { 64 };
            let n = (data.len() as u64).saturating_mul(ratio);
            if n > lim.max_stream_bytes {
                return Err(too_big(format!(
                    "the PDF holds a compressed stream that can expand to more than {} MiB",
                    mib(lim.max_stream_bytes)
                )));
            }
            total += n;
        } else if pos(b"/Filter").is_none() && data.len() > 8 {
            // an uncompressed content stream may hold inline images
            let mut acc = data.to_vec();
            inline_images(&mut acc, true, lim)?;
            total += data.len() as u64;
        }
        if total > budget_total {
            return Err(too_big(format!(
                "the PDF's streams add up to more than {} MiB when decompressed",
                mib(budget_total)
            )));
        }
    }
    Ok(())
}

/// Check every image dictionary of a parsed document.
pub fn check_images(pdf: &hayro::hayro_syntax::Pdf, lim: &Limits, stop: &dyn Fn() -> bool) -> Result<()> {
    use hayro::hayro_syntax::object::{Name, Object};
    for (i, obj) in pdf.objects().into_iter().enumerate() {
        if i % 64 == 0 && stop() {
            return Err(Error::Cancelled);
        }
        let Object::Stream(s) = obj else { continue };
        let d = s.dict();
        let is_image = d.get::<Name>(b"Subtype").is_some_and(|n| n.as_str() == "Image");
        let (w, h) = (d.get::<u32>(b"Width").map(u64::from), d.get::<u32>(b"Height").map(u64::from));
        let (Some(w), Some(h)) = (w, h) else { continue };
        if !is_image && !(d.contains_key(b"ColorSpace") || d.contains_key(b"BitsPerComponent")) {
            continue;
        }
        let mask = d.get::<bool>(b"ImageMask").unwrap_or(false);
        let bpc = if mask { 1 } else { d.get::<u32>(b"BitsPerComponent").map(u64::from).unwrap_or(8).clamp(1, 16) };
        let comps = if mask { 1 } else { components(&d.get::<Object>(b"ColorSpace")) };
        let cost = image_cost(w, h, comps, bpc);
        if cost > u128::from(lim.max_image_bytes) {
            return Err(too_big(format!(
                "the PDF holds an image of {w} x {h} pixels (about {} MiB when decoded, the limit is {} MiB)",
                mib(cost.min(u128::from(u64::MAX)) as u64),
                mib(lim.max_image_bytes)
            )));
        }
    }
    Ok(())
}

fn components(cs: &Option<hayro::hayro_syntax::object::Object<'_>>) -> u64 {
    use hayro::hayro_syntax::object::{Name, Object, Stream};
    match cs {
        Some(Object::Name(n)) => components_of_name(n.as_str()),
        Some(Object::Array(a)) => {
            let mut it = a.flex_iter();
            let first = it.next::<Name>().map(|n| n.as_str().to_string()).unwrap_or_default();
            match first.as_str() {
                "ICCBased" => {
                    it.next::<Stream>().and_then(|s| s.dict().get::<u32>(b"N")).map(u64::from).unwrap_or(4).clamp(1, 32)
                }
                "DeviceN" => 4,
                other => components_of_name(other),
            }
        }
        _ => 4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    use pdf_writer::Finish;
    use std::io::Write;

    const LIM: Limits = Limits { max_image_bytes: 64 << 20, max_stream_bytes: 32 << 20 };

    fn no_stop() -> bool {
        false
    }

    fn deflate(n: usize) -> Vec<u8> {
        let mut z = ZlibEncoder::new(Vec::new(), Compression::fast());
        let chunk = vec![0u8; 1 << 20];
        for _ in 0..n / (1 << 20) {
            z.write_all(&chunk).unwrap();
        }
        z.finish().unwrap()
    }

    fn pdf_with_stream(dict: &str, body: &[u8]) -> Vec<u8> {
        let mut v = b"%PDF-1.5\n1 0 obj\n<< ".to_vec();
        v.extend_from_slice(dict.as_bytes());
        v.extend_from_slice(b" >>\nstream\n");
        v.extend_from_slice(body);
        v.extend_from_slice(b"\nendstream\nendobj\n");
        v
    }

    #[test]
    fn a_flate_bomb_is_counted_not_inflated() {
        let z = deflate(100 << 20);
        assert!(z.len() < 1 << 20, "{}", z.len());
        let pdf = pdf_with_stream("/Filter /FlateDecode /Length 1", &z);
        let e = scan_streams(&pdf, &LIM, &no_stop).unwrap_err();
        assert!(e.to_string().contains("expands to more than 32 MiB"), "{e}");
        // an ordinary one passes
        let ok = pdf_with_stream("/Filter /FlateDecode", &deflate(1 << 20));
        scan_streams(&ok, &LIM, &no_stop).unwrap();
    }

    #[test]
    fn an_ascii85_wrapped_bomb_is_found_too() {
        // [ /ASCII85Decode /FlateDecode ]
        let z = deflate(100 << 20);
        let mut a85 = Vec::new();
        for ch in z.chunks(4) {
            let mut b = [0u8; 4];
            b[..ch.len()].copy_from_slice(ch);
            let mut v = u32::from_be_bytes(b);
            let mut d = [0u8; 5];
            for x in d.iter_mut().rev() {
                *x = (v % 85) as u8 + b'!';
                v /= 85;
            }
            a85.extend_from_slice(&d[..ch.len() + 1]);
        }
        a85.extend_from_slice(b"~>");
        let pdf = pdf_with_stream("/Filter [/ASCII85Decode /FlateDecode]", &a85);
        assert!(scan_streams(&pdf, &LIM, &no_stop).is_err());
    }

    #[test]
    fn lzw_and_run_length_are_bounded_by_their_worst_case_ratio() {
        let big = vec![0u8; 20_000];
        let lzw = pdf_with_stream("/Filter /LZWDecode", &big);
        assert!(scan_streams(&lzw, &LIM, &no_stop).is_err());
        let rl = pdf_with_stream("/Filter /RunLengthDecode", &big);
        scan_streams(&rl, &LIM, &no_stop).unwrap();
    }

    #[test]
    fn an_inline_image_with_huge_dimensions_is_refused() {
        let content = b"q 100 0 0 100 0 0 cm\nBI /W 30000 /H 30000 /CS /RGB /BPC 8 /F /Fl ID \x00\x01 EI Q\n";
        let z = {
            let mut e = ZlibEncoder::new(Vec::new(), Compression::fast());
            e.write_all(content).unwrap();
            e.finish().unwrap()
        };
        let pdf = pdf_with_stream("/Filter /FlateDecode", &z);
        let e = scan_streams(&pdf, &LIM, &no_stop).unwrap_err();
        assert!(e.to_string().contains("inline image of 30000 x 30000"), "{e}");
        // uncompressed content, header split across the read boundary is covered by the tail logic
        let plain = pdf_with_stream("", content);
        assert!(scan_streams(&plain, &LIM, &no_stop).is_err());
        let small = pdf_with_stream("", b"q BI /W 10 /H 10 /CS /G /BPC 8 ID 0123456789 EI Q");
        scan_streams(&small, &LIM, &no_stop).unwrap();
    }

    #[test]
    fn a_huge_image_dictionary_is_refused_before_any_decoding() {
        // a real, parsable PDF with a 30000 x 30000 RGB image whose data is tiny
        let mut b = pdf_writer::Pdf::new();
        let (cat, tree, page, content, img) = (
            pdf_writer::Ref::new(1),
            pdf_writer::Ref::new(2),
            pdf_writer::Ref::new(3),
            pdf_writer::Ref::new(4),
            pdf_writer::Ref::new(5),
        );
        b.catalog(cat).pages(tree);
        b.pages(tree).kids([page]).count(1);
        let mut p = b.page(page);
        p.parent(tree).media_box(pdf_writer::Rect::new(0.0, 0.0, 200.0, 200.0)).contents(content);
        p.resources().x_objects().pair(pdf_writer::Name(b"Im"), img);
        p.finish();
        b.stream(content, b"q 200 0 0 200 0 0 cm /Im Do Q");
        let data = deflate(1 << 20);
        let mut im = b.image_xobject(img, &data);
        im.filter(pdf_writer::Filter::FlateDecode);
        im.width(30000).height(30000);
        im.color_space().device_rgb();
        im.bits_per_component(8);
        im.finish();
        let bytes = b.finish();
        scan_streams(&bytes, &LIM, &no_stop).unwrap();
        let pdf = hayro::hayro_syntax::Pdf::new(std::sync::Arc::new(bytes)).unwrap();
        let e = check_images(&pdf, &LIM, &no_stop).unwrap_err();
        assert!(e.to_string().contains("30000 x 30000"), "{e}");
        // a modest image is fine
        let fine = Limits { max_image_bytes: 8 << 30, max_stream_bytes: 4 << 30 };
        check_images(&pdf, &fine, &no_stop).unwrap();
    }

    #[test]
    fn the_scan_stops_when_told_to() {
        let pdf = pdf_with_stream("/Filter /FlateDecode", &deflate(4 << 20));
        assert!(matches!(scan_streams(&pdf, &LIM, &|| true), Err(Error::Cancelled)));
    }
}
