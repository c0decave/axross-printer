//! PCL XL (PCL 6) raster output: a session with one image per page, raw
//! (uncompressed) rows padded to 4 bytes. Tag and attribute numbers follow
//! the public-domain tables of PCLParaphernalia (Unlicense); the stream
//! grammar (data-type tags, attribute tags, embedded data) follows the PCL XL
//! Protocol Class 2.0 description. UNVERIFIED on hardware: tested against
//! the reader below only.

use crate::{JobSpec, Page, PixelFormat, Result};
use axross_printer_core::job::Duplex;
use std::io::Write;

// data types
const UBYTE: u8 = 0xc0;
const UINT16: u8 = 0xc1;
const SINT16: u8 = 0xc3;
const UBYTE_ARRAY: u8 = 0xc8;
const UINT16_XY: u8 = 0xd1;
const SINT16_XY: u8 = 0xd3;
const ATTR_UBYTE: u8 = 0xf8;
const ATTR_UINT16: u8 = 0xf9;
const EMBED_LEN32: u8 = 0xfa;
const EMBED_LEN8: u8 = 0xfb;

// operators
pub const BEGIN_SESSION: u8 = 0x41;
pub const END_SESSION: u8 = 0x42;
pub const BEGIN_PAGE: u8 = 0x43;
pub const END_PAGE: u8 = 0x44;
pub const OPEN_DATA_SOURCE: u8 = 0x48;
pub const CLOSE_DATA_SOURCE: u8 = 0x49;
pub const SET_COLOR_SPACE: u8 = 0x6a;
pub const SET_CURSOR: u8 = 0x6b;
pub const SET_PAGE_ORIGIN: u8 = 0x75;
pub const BEGIN_IMAGE: u8 = 0xb0;
pub const READ_IMAGE: u8 = 0xb1;
pub const END_IMAGE: u8 = 0xb2;

// attributes
const A_COLOR_SPACE: u8 = 0x03;
const A_ORIENTATION: u8 = 0x28;
const A_MEDIA_SIZE: u8 = 0x25;
const A_PAGE_ORIGIN: u8 = 0x2a;
const A_PAGE_COPIES: u8 = 0x31;
const A_DUPLEX_MODE: u8 = 0x35;
const A_DUPLEX_SIDE: u8 = 0x36;
const A_SIMPLEX_MODE: u8 = 0x34;
const A_POINT: u8 = 0x4c;
const A_COLOR_DEPTH: u8 = 0x62;
const A_BLOCK_HEIGHT: u8 = 0x63;
const A_COLOR_MAPPING: u8 = 0x64;
const A_COMPRESS: u8 = 0x65;
const A_DEST_SIZE: u8 = 0x67;
const A_PAD_BYTES_MULTIPLE: u8 = 0x6e;
const A_SRC_HEIGHT: u8 = 0x6b;
const A_SRC_WIDTH: u8 = 0x6c;
const A_START_LINE: u8 = 0x6d;
const A_DATA_ORG: u8 = 0x82;
const A_MEASURE: u8 = 0x86;
const A_UPM: u8 = 0x89;
const A_SOURCE_TYPE: u8 = 0x88;
const A_ERROR_REPORT: u8 = 0x8f;

fn ubyte(o: &mut Vec<u8>, attr: u8, v: u8) {
    o.extend_from_slice(&[UBYTE, v, ATTR_UBYTE, attr]);
}
fn uint16(o: &mut Vec<u8>, attr: u8, v: u16) {
    o.push(UINT16);
    o.extend_from_slice(&v.to_le_bytes());
    o.extend_from_slice(&[ATTR_UBYTE, attr]);
}
fn uint16_xy(o: &mut Vec<u8>, attr: u8, x: u16, y: u16) {
    o.push(UINT16_XY);
    o.extend_from_slice(&x.to_le_bytes());
    o.extend_from_slice(&y.to_le_bytes());
    o.extend_from_slice(&[ATTR_UBYTE, attr]);
}
fn sint16_xy(o: &mut Vec<u8>, attr: u8, x: i16, y: i16) {
    o.push(SINT16_XY);
    o.extend_from_slice(&x.to_le_bytes());
    o.extend_from_slice(&y.to_le_bytes());
    o.extend_from_slice(&[ATTR_UBYTE, attr]);
}

/// PCL XL media size enum (attr 0x25) for the closest standard size.
pub fn media_code(pt: (u32, u32)) -> u8 {
    // (code, w, h) in points
    const T: [(u8, u32, u32); 7] =
        [(0, 612, 792), (1, 612, 1008), (2, 595, 842), (3, 522, 756), (4, 792, 1224), (5, 842, 1191), (16, 420, 595)];
    let (w, h) = if pt.0 <= pt.1 { pt } else { (pt.1, pt.0) };
    T.iter().min_by_key(|(_, tw, th)| tw.abs_diff(w) + th.abs_diff(h)).map(|t| t.0).unwrap_or(2)
}

/// The stream, from the `) HP-PCL XL` line to the closing `EndSession`
/// (no PJL, no UEL: the job wrapper adds those).
pub fn write_pclxl<W: Write>(w: &mut W, job: &JobSpec, pages: impl IntoIterator<Item = Result<Page>>) -> Result<()> {
    if job.dpi_x != job.dpi_y || job.dpi_x == 0 || job.dpi_x > 65535 {
        return Err("PCL XL needs a square resolution".into());
    }
    let io = |e: std::io::Error| e.to_string();
    let mut o = Vec::new();
    o.extend_from_slice(b") HP-PCL XL;2;0;axross-printer\n");
    ubyte(&mut o, A_MEASURE, 0);
    uint16_xy(&mut o, A_UPM, job.dpi_x as u16, job.dpi_y as u16);
    ubyte(&mut o, A_ERROR_REPORT, 0);
    o.push(BEGIN_SESSION);
    ubyte(&mut o, A_SOURCE_TYPE, 0);
    ubyte(&mut o, A_DATA_ORG, 1);
    o.push(OPEN_DATA_SOURCE);
    w.write_all(&o).map_err(io)?;
    let mut count = 0usize;
    for (i, p) in pages.into_iter().enumerate() {
        let p = &p?;
        count += 1;
        if p.width == 0 || p.height == 0 || p.width > 65535 || p.height > 65535 {
            return Err("page too large for PCL XL (65535 pixels)".into());
        }
        o.clear();
        ubyte(&mut o, A_ORIENTATION, 0);
        ubyte(&mut o, A_MEDIA_SIZE, media_code(job.media_pt));
        match job.duplex {
            Duplex::Off => ubyte(&mut o, A_SIMPLEX_MODE, 0),
            d => {
                // binding: 0 horizontal (long edge of a portrait page: PCL XL "vertical" binding is the long edge)
                ubyte(&mut o, A_DUPLEX_MODE, if d == Duplex::Long { 1 } else { 0 });
                ubyte(&mut o, A_DUPLEX_SIDE, (i % 2) as u8);
            }
        }
        o.push(BEGIN_PAGE);
        uint16_xy(&mut o, A_PAGE_ORIGIN, 0, 0);
        o.push(SET_PAGE_ORIGIN);
        sint16_xy(&mut o, A_POINT, 0, 0);
        o.push(SET_CURSOR);
        let (cs, depth) = match p.format {
            PixelFormat::Rgb8 => (2u8, 2u8),
            PixelFormat::Gray8 => (1, 2),
            PixelFormat::Mono1 => (1, 0),
        };
        ubyte(&mut o, A_COLOR_SPACE, cs);
        o.push(SET_COLOR_SPACE);
        ubyte(&mut o, A_COLOR_MAPPING, 0);
        ubyte(&mut o, A_COLOR_DEPTH, depth);
        uint16(&mut o, A_SRC_WIDTH, p.width as u16);
        uint16(&mut o, A_SRC_HEIGHT, p.height as u16);
        uint16_xy(&mut o, A_DEST_SIZE, p.width as u16, p.height as u16);
        o.push(BEGIN_IMAGE);
        w.write_all(&o).map_err(io)?;
        // rows padded to a multiple of 4 bytes; blocks of about 32 KiB
        let stride = p.stride();
        let padded = stride.div_ceil(4) * 4;
        let rows_per_block = (32 * 1024 / padded).max(1);
        let mut y = 0usize;
        let mut block = Vec::new();
        while y < p.height as usize {
            let n = rows_per_block.min(p.height as usize - y);
            block.clear();
            for r in y..y + n {
                let row = &p.data[r * stride..(r + 1) * stride];
                if p.format == PixelFormat::Mono1 {
                    // PCL XL gray 1 bit: 0 is black
                    block.extend(row.iter().map(|b| !b));
                } else {
                    block.extend_from_slice(row);
                }
                block.resize(block.len() + (padded - stride), 0);
            }
            o.clear();
            uint16(&mut o, A_START_LINE, y as u16);
            uint16(&mut o, A_BLOCK_HEIGHT, n as u16);
            ubyte(&mut o, A_COMPRESS, 0);
            // rows are padded to 4 bytes: said, not left to the default
            ubyte(&mut o, A_PAD_BYTES_MULTIPLE, 4);
            o.push(READ_IMAGE);
            if block.len() < 256 {
                o.extend_from_slice(&[EMBED_LEN8, block.len() as u8]);
            } else {
                o.push(EMBED_LEN32);
                o.extend_from_slice(&(block.len() as u32).to_le_bytes());
            }
            w.write_all(&o).map_err(io)?;
            w.write_all(&block).map_err(io)?;
            y += n;
        }
        o.clear();
        o.push(END_IMAGE);
        uint16(&mut o, A_PAGE_COPIES, job.copies.clamp(1, 999) as u16);
        o.push(END_PAGE);
        w.write_all(&o).map_err(io)?;
    }
    if count == 0 {
        return Err("no pages".into());
    }
    o.clear();
    o.push(CLOSE_DATA_SOURCE);
    o.push(END_SESSION);
    w.write_all(&o).map_err(io)
}

/// What the reader found: one entry per page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XlPage {
    pub width: u32,
    pub height: u32,
    pub gray: bool,
    pub depth: u8,
    pub media: u8,
    pub copies: u32,
    /// The image rows (unpadded), as in the stream (1-bit: 0 = black).
    pub rows: Vec<u8>,
}

/// A reader of the subset the writer produces (and the grammar around it):
/// bounded, panic-free, rejects anything it does not know.
pub fn read_pclxl(b: &[u8], max_bytes: usize) -> Result<Vec<XlPage>> {
    let nl = b.iter().position(|&c| c == b'\n').ok_or("no stream header")?;
    if !b.starts_with(b") HP-PCL XL;") || nl > 200 {
        return Err("not a PCL XL stream".into());
    }
    let mut pos = nl + 1;
    let mut pages: Vec<XlPage> = Vec::new();
    let mut attrs: Vec<(u8, Vec<i64>)> = Vec::new();
    let mut vals: Vec<i64> = Vec::new();
    let mut cur: Option<XlPage> = None;
    let mut colorspace = 1u8;
    let mut stride = 0usize;
    let mut padded = 0usize;
    let mut total = 0usize;
    let get = |attrs: &Vec<(u8, Vec<i64>)>, id: u8| attrs.iter().rev().find(|(a, _)| *a == id).map(|(_, v)| v.clone());
    let le = |s: &[u8]| -> i64 { s.iter().rev().fold(0i64, |a, &x| (a << 8) | x as i64) };
    while pos < b.len() {
        let t = b[pos];
        pos += 1;
        match t {
            0x20 | 0x0a | 0x0d | 0x09 => {}
            UBYTE | UINT16 | SINT16 | 0xc2 | 0xc4 | UINT16_XY | SINT16_XY | 0xd0 | 0xd2 | 0xd4 => {
                let (n, per, signed) = match t {
                    UBYTE => (1, 1, false),
                    UINT16 => (1, 2, false),
                    SINT16 => (1, 2, true),
                    0xc2 => (1, 4, false),
                    0xc4 => (1, 4, true),
                    0xd0 => (2, 1, false),
                    UINT16_XY => (2, 2, false),
                    SINT16_XY => (2, 2, true),
                    0xd2 => (2, 4, false),
                    _ => (2, 4, true),
                };
                let mut v = Vec::new();
                for _ in 0..n {
                    let s = b.get(pos..pos + per).ok_or("truncated value")?;
                    pos += per;
                    let mut x = le(s);
                    if signed && per < 8 && x >= 1i64 << (per * 8 - 1) {
                        x -= 1i64 << (per * 8);
                    }
                    v.push(x);
                }
                vals = v;
            }
            UBYTE_ARRAY => {
                let len_tag = *b.get(pos).ok_or("truncated array")?;
                let (n, used) = match len_tag {
                    UBYTE => (*b.get(pos + 1).ok_or("truncated array")? as usize, 2),
                    UINT16 => (le(b.get(pos + 1..pos + 3).ok_or("truncated array")?) as usize, 3),
                    _ => return Err("bad array length".into()),
                };
                pos += used + n;
                vals = vec![];
            }
            ATTR_UBYTE | ATTR_UINT16 => {
                let w = if t == ATTR_UBYTE { 1 } else { 2 };
                let id = le(b.get(pos..pos + w).ok_or("truncated attribute")?) as u8;
                pos += w;
                attrs.push((id, std::mem::take(&mut vals)));
            }
            SET_COLOR_SPACE => {
                colorspace = get(&attrs, A_COLOR_SPACE).and_then(|v| v.first().copied()).unwrap_or(1) as u8;
                attrs.clear();
            }
            BEGIN_SESSION | OPEN_DATA_SOURCE | SET_PAGE_ORIGIN | SET_CURSOR => attrs.clear(),
            BEGIN_PAGE => {
                let media = get(&attrs, A_MEDIA_SIZE).and_then(|v| v.first().copied()).unwrap_or(255) as u8;
                cur = Some(XlPage { width: 0, height: 0, gray: false, depth: 0, media, copies: 1, rows: Vec::new() });
                attrs.clear();
            }
            BEGIN_IMAGE => {
                let c = cur.as_mut().ok_or("BeginImage outside a page")?;
                let f = |id: u8| get(&attrs, id).and_then(|v| v.first().copied()).ok_or("missing image attribute");
                c.width = f(A_SRC_WIDTH)? as u32;
                c.height = f(A_SRC_HEIGHT)? as u32;
                c.depth = f(A_COLOR_DEPTH)? as u8;
                c.gray = colorspace == 1;
                if f(A_COLOR_MAPPING)? != 0 {
                    return Err("only direct pixels are supported".into());
                }
                attrs.clear();
                if (c.width as usize).saturating_mul(c.height as usize) > max_bytes {
                    return Err("image too large".into());
                }
            }
            READ_IMAGE => {
                let c = cur.as_mut().ok_or("ReadImage outside a page")?;
                if get(&attrs, A_COMPRESS).and_then(|v| v.first().copied()) != Some(0) {
                    return Err("only uncompressed image data is supported".into());
                }
                let start = get(&attrs, A_START_LINE).and_then(|v| v.first().copied()).ok_or("no StartLine")? as usize;
                let bh = get(&attrs, A_BLOCK_HEIGHT).and_then(|v| v.first().copied()).ok_or("no BlockHeight")? as usize;
                attrs.clear();
                // embedded data
                let (len, used) = match *b.get(pos).ok_or("no data")? {
                    EMBED_LEN8 => (*b.get(pos + 1).ok_or("truncated length")? as usize, 2),
                    EMBED_LEN32 => (le(b.get(pos + 1..pos + 5).ok_or("truncated length")?) as usize, 5),
                    _ => return Err("ReadImage without embedded data".into()),
                };
                pos += used;
                let data = b.get(pos..pos.checked_add(len).ok_or("bad length")?).ok_or("image data truncated")?;
                pos += len;
                let bits = match (c.depth, c.gray) {
                    (0, _) => 1usize,
                    _ => 8,
                };
                let comps = if c.depth == 2 && !c.gray { 3 } else { 1 };
                stride = (c.width as usize * bits * comps).div_ceil(8);
                padded = stride.div_ceil(4) * 4;
                if start != c.rows.len() / stride.max(1) || len != bh * padded {
                    return Err("image block does not fit".into());
                }
                total += len;
                if total > max_bytes {
                    return Err("image data too large".into());
                }
                for r in 0..bh {
                    c.rows.extend_from_slice(&data[r * padded..r * padded + stride]);
                }
            }
            END_IMAGE => {}
            END_PAGE => {
                let mut c = cur.take().ok_or("EndPage outside a page")?;
                c.copies = get(&attrs, A_PAGE_COPIES).and_then(|v| v.first().copied()).unwrap_or(1) as u32;
                attrs.clear();
                if c.rows.len() != stride * c.height as usize {
                    return Err("page incomplete".into());
                }
                pages.push(c);
            }
            CLOSE_DATA_SOURCE => {}
            END_SESSION => return Ok(pages),
            o => return Err(format!("unknown tag 0x{o:02x} at {}", pos - 1)),
        }
        let _ = padded;
    }
    Err("stream ends without EndSession".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(w: u32, h: u32, f: PixelFormat) -> Page {
        let n = Page::stride_of(w, f) * h as usize;
        Page::new(w, h, f, (0..n).map(|i| (i * 11 % 256) as u8).collect()).unwrap()
    }

    #[test]
    fn media_codes() {
        assert_eq!(media_code((595, 842)), 2);
        assert_eq!(media_code((612, 792)), 0);
        assert_eq!(media_code((842, 595)), 2);
        assert_eq!(media_code((420, 595)), 16);
    }

    #[test]
    fn stream_starts_and_ends_like_pclxl() {
        let mut o = Vec::new();
        let mut j = JobSpec::new(600, (595, 842), "iso_a4_210x297mm");
        j.copies = 2;
        write_pclxl(&mut o, &j, crate::ok_pages(&[page(10, 10, PixelFormat::Gray8)])).unwrap();
        assert!(o.starts_with(b") HP-PCL XL;2;0;"));
        assert_eq!(*o.last().unwrap(), END_SESSION);
        // BeginSession is preceded by Measure(inch), UnitsPerMeasure(600,600)
        let i = o.iter().position(|&c| c == BEGIN_SESSION).unwrap();
        assert_eq!(&o[i - 4..i], [0xc0, 0, 0xf8, 0x8f]);
    }

    #[test]
    fn round_trip_formats_and_sizes() {
        for f in [PixelFormat::Gray8, PixelFormat::Rgb8, PixelFormat::Mono1] {
            for (w, h) in [(1u32, 1u32), (3, 7), (33, 50), (700, 9), (2480, 4)] {
                let pages = vec![page(w, h, f), page(w, h, f)];
                let mut o = Vec::new();
                let mut j = JobSpec::new(300, (595, 842), "x");
                j.copies = 3;
                j.duplex = Duplex::Long;
                write_pclxl(&mut o, &j, crate::ok_pages(&pages)).unwrap();
                let dec = read_pclxl(&o, 1 << 28).unwrap_or_else(|e| panic!("{f:?} {w}x{h}: {e}"));
                assert_eq!(dec.len(), 2);
                assert_eq!(dec[0].copies, 3);
                assert_eq!((dec[0].width, dec[0].height), (w, h));
                let want: Vec<u8> = if f == PixelFormat::Mono1 {
                    pages[0].data.iter().map(|b| !b).collect()
                } else {
                    pages[0].data.clone()
                };
                assert_eq!(dec[0].rows, want, "{f:?} {w}x{h}");
            }
        }
    }

    #[test]
    fn rejects_garbage_without_panicking() {
        assert!(read_pclxl(b"nope", 100).is_err());
        let mut o = Vec::new();
        write_pclxl(&mut o, &JobSpec::new(300, (595, 842), "x"), crate::ok_pages(&[page(8, 8, PixelFormat::Rgb8)]))
            .unwrap();
        let mut seed = 21u32;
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
            if rnd() % 3 == 0 {
                m.truncate(rnd() as usize % m.len());
            }
            let _ = read_pclxl(&m, 1 << 20);
        }
    }

    #[test]
    fn page_too_large() {
        let mut o = Vec::new();
        let p = Page { width: 70000, height: 1, format: PixelFormat::Gray8, data: vec![0; 70000] };
        assert!(write_pclxl(&mut o, &JobSpec::new(300, (595, 842), "x"), crate::ok_pages(&[p])).is_err());
    }
}
