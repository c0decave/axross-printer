//! PWG Raster (PWG 5102.4) and Apple Raster (URF). Header layout and
//! behaviour follow CUPS' `cups/raster-stream.c`: the 4-byte sync `RaS2`,
//! then per page a 1796-byte big-endian page header and the packbits rows
//! (docs/DESIGN.md 4.4). URF: `UNIRAST\0`, the page count, then per page a
//! 32-byte header.

use crate::{JobSpec, Page, PixelFormat, Result, packbits};
use axross_printer_core::job::Duplex;
use std::io::Write;

pub const SYNC: &[u8; 4] = b"RaS2";
pub const HEADER_LEN: usize = 1796;
pub const MAX_PIXELS: usize = 1 << 30;

// cups_cspace_t
pub const CSPACE_K: u32 = 3;
pub const CSPACE_SW: u32 = 18;
pub const CSPACE_SRGB: u32 = 19;

/// The back side of a duplex sheet (`pwg-raster-document-sheet-back`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SheetBack {
    #[default]
    Normal,
    Rotated,
    ManualTumble,
    Flipped,
}

impl SheetBack {
    pub fn parse(s: &str) -> SheetBack {
        match s {
            "rotated" => SheetBack::Rotated,
            "manual-tumble" => SheetBack::ManualTumble,
            "flipped" => SheetBack::Flipped,
            _ => SheetBack::Normal,
        }
    }

    /// (CrossFeedTransform, FeedTransform) of a back-side page.
    pub fn transforms(self, tumble: bool) -> (i32, i32) {
        match self {
            SheetBack::Normal => (1, 1),
            SheetBack::Rotated => (-1, -1),
            SheetBack::ManualTumble => {
                if tumble {
                    (-1, -1)
                } else {
                    (1, 1)
                }
            }
            SheetBack::Flipped => {
                if tumble {
                    (-1, 1)
                } else {
                    (1, -1)
                }
            }
        }
    }

    /// Apply the transform to the pixels of a back-side page.
    pub fn apply(self, tumble: bool, page: &Page) -> Page {
        match self.transforms(tumble) {
            (1, 1) => page.clone(),
            (-1, -1) => crate::convert::rotate180(page),
            (-1, 1) => crate::convert::flip_horizontal(page),
            _ => crate::convert::flip_vertical(page),
        }
    }
}

/// The page header fields we set (every other byte of the 1796 is zero).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PwgHeader {
    pub media_class: String,
    pub media_color: String,
    pub media_type: String,
    pub output_type: String,
    pub duplex: bool,
    pub tumble: bool,
    pub hw_resolution: (u32, u32),
    pub imaging_bbox: [u32; 4],
    pub media_position: u32,
    pub num_copies: u32,
    pub page_size: (u32, u32),
    pub width: u32,
    pub height: u32,
    pub bits_per_color: u32,
    pub bits_per_pixel: u32,
    pub bytes_per_line: u32,
    pub color_space: u32,
    pub num_colors: u32,
    pub total_page_count: u32,
    pub cross_feed_transform: i32,
    pub feed_transform: i32,
    pub image_box: [u32; 4],
    pub alternate_primary: u32,
    pub print_quality: u32,
    pub rendering_intent: String,
    pub page_size_name: String,
}

impl PwgHeader {
    pub fn for_page(
        job: &JobSpec,
        page: &Page,
        back: SheetBack,
        back_side: bool,
        total_pages: u32,
    ) -> Result<PwgHeader> {
        let (bpc, bpp, cs) = match page.format {
            PixelFormat::Mono1 => (1, 1, CSPACE_K),
            PixelFormat::Gray8 => (8, 8, CSPACE_SW),
            PixelFormat::Rgb8 => (8, 24, CSPACE_SRGB),
        };
        let tumble = job.duplex == Duplex::Short;
        let (cross, feed) = if back_side && job.duplex != Duplex::Off { back.transforms(tumble) } else { (1, 1) };
        Ok(PwgHeader {
            media_class: "PwgRaster".into(),
            media_color: String::new(),
            media_type: job.media_type.clone(),
            output_type: String::new(),
            duplex: job.duplex != Duplex::Off,
            tumble,
            hw_resolution: (job.dpi_x, job.dpi_y),
            imaging_bbox: [0, 0, job.media_pt.0, job.media_pt.1],
            media_position: 0,
            num_copies: job.copies,
            page_size: job.media_pt,
            width: page.width,
            height: page.height,
            bits_per_color: bpc,
            bits_per_pixel: bpp,
            bytes_per_line: (page.width as u64 * bpp as u64).div_ceil(8) as u32,
            color_space: cs,
            num_colors: bpp / bpc,
            total_page_count: total_pages,
            cross_feed_transform: cross,
            feed_transform: feed,
            image_box: [0; 4],
            alternate_primary: 0xff_ffff,
            print_quality: job.quality,
            rendering_intent: String::new(),
            page_size_name: job.media_name.clone(),
        })
    }

    pub fn to_bytes(&self) -> [u8; HEADER_LEN] {
        let mut h = [0u8; HEADER_LEN];
        let s = |h: &mut [u8; HEADER_LEN], off: usize, v: &str| {
            let b = v.as_bytes();
            let n = b.len().min(63);
            h[off..off + n].copy_from_slice(&b[..n]);
        };
        let u = |h: &mut [u8; HEADER_LEN], off: usize, v: u32| h[off..off + 4].copy_from_slice(&v.to_be_bytes());
        s(&mut h, 0, &self.media_class);
        s(&mut h, 64, &self.media_color);
        s(&mut h, 128, &self.media_type);
        s(&mut h, 192, &self.output_type);
        u(&mut h, 272, self.duplex as u32);
        u(&mut h, 276, self.hw_resolution.0);
        u(&mut h, 280, self.hw_resolution.1);
        for (i, v) in self.imaging_bbox.iter().enumerate() {
            u(&mut h, 284 + 4 * i, *v);
        }
        u(&mut h, 324, self.media_position);
        u(&mut h, 340, self.num_copies);
        u(&mut h, 352, self.page_size.0);
        u(&mut h, 356, self.page_size.1);
        u(&mut h, 368, self.tumble as u32);
        u(&mut h, 372, self.width);
        u(&mut h, 376, self.height);
        u(&mut h, 384, self.bits_per_color);
        u(&mut h, 388, self.bits_per_pixel);
        u(&mut h, 392, self.bytes_per_line);
        u(&mut h, 396, 0); // chunked
        u(&mut h, 400, self.color_space);
        u(&mut h, 420, self.num_colors);
        // cupsInteger[0..16] at 452
        u(&mut h, 452, self.total_page_count);
        u(&mut h, 456, self.cross_feed_transform as u32);
        u(&mut h, 460, self.feed_transform as u32);
        for (i, v) in self.image_box.iter().enumerate() {
            u(&mut h, 464 + 4 * i, *v);
        }
        u(&mut h, 452 + 4 * 7, self.alternate_primary);
        u(&mut h, 452 + 4 * 8, self.print_quality);
        s(&mut h, 1668, &self.rendering_intent);
        s(&mut h, 1732, &self.page_size_name);
        h
    }

    pub fn from_bytes(b: &[u8]) -> Result<PwgHeader> {
        if b.len() < HEADER_LEN {
            return Err("PWG page header truncated".into());
        }
        let u = |off: usize| u32::from_be_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]]);
        let s = |off: usize| String::from_utf8_lossy(&b[off..off + 64]).split('\0').next().unwrap_or("").to_string();
        Ok(PwgHeader {
            media_class: s(0),
            media_color: s(64),
            media_type: s(128),
            output_type: s(192),
            duplex: u(272) != 0,
            tumble: u(368) != 0,
            hw_resolution: (u(276), u(280)),
            imaging_bbox: [u(284), u(288), u(292), u(296)],
            media_position: u(324),
            num_copies: u(340),
            page_size: (u(352), u(356)),
            width: u(372),
            height: u(376),
            bits_per_color: u(384),
            bits_per_pixel: u(388),
            bytes_per_line: u(392),
            color_space: u(400),
            num_colors: u(420),
            total_page_count: u(452),
            cross_feed_transform: u(456) as i32,
            feed_transform: u(460) as i32,
            image_box: [u(464), u(468), u(472), u(476)],
            alternate_primary: u(452 + 28),
            print_quality: u(452 + 32),
            rendering_intent: s(1668),
            page_size_name: s(1732),
        })
    }
}

fn check_job(job: &JobSpec, total: usize) -> Result<()> {
    if total == 0 {
        return Err("no pages".into());
    }
    if job.dpi_x == 0 || job.dpi_y == 0 {
        return Err("resolution is zero".into());
    }
    Ok(())
}

fn check_page(p: &Page) -> Result<()> {
    if p.width == 0
        || p.height == 0
        || (p.width as usize).saturating_mul(p.height as usize) > MAX_PIXELS
        || p.data.len() != p.stride() * p.height as usize
    {
        return Err("a page has bad dimensions".into());
    }
    Ok(())
}

/// Write a PWG Raster document. `Mono1` pages are `black_1`, `Gray8`
/// `sgray_8`, `Rgb8` `srgb_8`.
pub fn write_pwg<W: Write>(
    w: &mut W,
    job: &JobSpec,
    back: SheetBack,
    total: usize,
    pages: impl IntoIterator<Item = Result<Page>>,
) -> Result<()> {
    check_job(job, total)?;
    let io = |e: std::io::Error| e.to_string();
    w.write_all(SYNC).map_err(io)?;
    let mut buf = Vec::new();
    for (i, p) in pages.into_iter().enumerate() {
        let p = p?;
        check_page(&p)?;
        let back_side = job.duplex != Duplex::Off && i % 2 == 1;
        let transformed;
        let page = if back_side {
            transformed = back.apply(job.duplex == Duplex::Short, &p);
            &transformed
        } else {
            &p
        };
        let h = PwgHeader::for_page(job, page, back, back_side, 0)?;
        w.write_all(&h.to_bytes()).map_err(io)?;
        buf.clear();
        let bpp = page.format.bits_per_pixel().div_ceil(8) as usize;
        packbits::encode_page(&page.data, page.stride(), page.height as usize, bpp, &mut buf);
        w.write_all(&buf).map_err(io)?;
    }
    Ok(())
}

/// A decoded page (for tests and `--verify`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decoded {
    pub header: PwgHeader,
    pub rows: Vec<u8>,
}

pub fn read_pwg(b: &[u8], max_bytes: usize) -> Result<Vec<Decoded>> {
    if b.get(..4) != Some(SYNC) {
        return Err("not a PWG Raster stream (sync RaS2 missing)".into());
    }
    let mut pos = 4;
    let mut out = Vec::new();
    while pos < b.len() {
        let h = PwgHeader::from_bytes(&b[pos..])?;
        pos += HEADER_LEN;
        let bpp = h.bits_per_pixel.div_ceil(8).max(1) as usize;
        let (rows, used) =
            packbits::decode_page(&b[pos..], h.bytes_per_line as usize, h.height as usize, bpp, max_bytes)?;
        pos += used;
        out.push(Decoded { header: h, rows });
        if out.len() > 100_000 {
            return Err("too many pages".into());
        }
    }
    Ok(out)
}

// ----------------------------------------------------------------- Apple URF

pub const URF_MAGIC: &[u8; 8] = b"UNIRAST\0";

/// The URF media-type table index (cups/raster-stream.c, apple_media_types).
pub fn urf_media_type(name: &str) -> u8 {
    const T: [&str; 14] = [
        "auto",
        "stationery",
        "transparency",
        "envelope",
        "cardstock",
        "labels",
        "stationery-letterhead",
        "disc",
        "photographic-matte",
        "photographic-satin",
        "photographic-semi-gloss",
        "photographic-glossy",
        "photographic-high-gloss",
        "other",
    ];
    T.iter().position(|t| *t == name).unwrap_or(0) as u8
}

/// The 32-byte URF page header.
pub fn urf_page_header(job: &JobSpec, page: &Page) -> Result<[u8; 32]> {
    let (bpp, cs) = match page.format {
        PixelFormat::Gray8 => (8u8, 0u8), // CUPS_CSPACE_SW is written as 0
        PixelFormat::Rgb8 => (24, 1),     // CUPS_CSPACE_SRGB
        PixelFormat::Mono1 => return Err("URF has no 1-bit mode here: convert to gray first".into()),
    };
    let mut h = [0u8; 32];
    h[0] = bpp;
    h[1] = cs;
    h[2] = match job.duplex {
        Duplex::Off => 1,
        Duplex::Short => 2,
        Duplex::Long => 3,
    };
    h[3] = job.quality as u8;
    h[4] = urf_media_type(&job.media_type);
    h[12..16].copy_from_slice(&page.width.to_be_bytes());
    h[16..20].copy_from_slice(&page.height.to_be_bytes());
    h[20..24].copy_from_slice(&job.dpi_x.to_be_bytes());
    Ok(h)
}

/// Write an Apple Raster (URF) document. The two resolutions must be equal.
pub fn write_urf<W: Write>(
    w: &mut W,
    job: &JobSpec,
    total: usize,
    pages: impl IntoIterator<Item = Result<Page>>,
) -> Result<()> {
    check_job(job, total)?;
    if job.dpi_x != job.dpi_y {
        return Err("URF needs square resolution".into());
    }
    let io = |e: std::io::Error| e.to_string();
    w.write_all(URF_MAGIC).map_err(io)?;
    w.write_all(&(total as u32).to_be_bytes()).map_err(io)?;
    let mut buf = Vec::new();
    for p in pages {
        let p = p?;
        check_page(&p)?;
        w.write_all(&urf_page_header(job, &p)?).map_err(io)?;
        buf.clear();
        let bpp = (p.format.bits_per_pixel() / 8) as usize;
        packbits::encode_page(&p.data, p.stride(), p.height as usize, bpp, &mut buf);
        w.write_all(&buf).map_err(io)?;
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UrfPage {
    pub bpp: u8,
    pub colorspace: u8,
    pub duplex: u8,
    pub quality: u8,
    pub media_type: u8,
    pub width: u32,
    pub height: u32,
    pub dpi: u32,
    pub rows: Vec<u8>,
}

pub fn read_urf(b: &[u8], max_bytes: usize) -> Result<(u32, Vec<UrfPage>)> {
    if b.get(..8) != Some(URF_MAGIC) || b.len() < 12 {
        return Err("not an Apple Raster stream".into());
    }
    let count = u32::from_be_bytes([b[8], b[9], b[10], b[11]]);
    let mut pos = 12;
    let mut pages = Vec::new();
    while pos < b.len() {
        let h = b.get(pos..pos + 32).ok_or("URF page header truncated")?;
        pos += 32;
        let u = |o: usize| u32::from_be_bytes([h[o], h[o + 1], h[o + 2], h[o + 3]]);
        let (width, height, dpi) = (u(12), u(16), u(20));
        let bpp = (h[0] / 8).max(1) as usize;
        let stride = width as usize * bpp;
        let (rows, used) = packbits::decode_page(&b[pos..], stride, height as usize, bpp, max_bytes)?;
        pos += used;
        pages.push(UrfPage {
            bpp: h[0],
            colorspace: h[1],
            duplex: h[2],
            quality: h[3],
            media_type: h[4],
            width,
            height,
            dpi,
            rows,
        });
        if pages.len() > 100_000 {
            return Err("too many pages".into());
        }
    }
    Ok((count, pages))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(duplex: Duplex) -> JobSpec {
        let mut j = JobSpec::new(300, (595, 842), "iso_a4_210x297mm");
        j.duplex = duplex;
        j
    }

    fn test_page(w: u32, h: u32, f: PixelFormat) -> Page {
        let stride = Page::stride_of(w, f);
        let mut d = vec![0u8; stride * h as usize];
        for y in 0..h as usize {
            for x in 0..stride {
                d[y * stride + x] = if y % 7 < 3 { 0xff } else { ((x * 13 + y * 5) % 251) as u8 };
            }
        }
        if f == PixelFormat::Mono1 && !w.is_multiple_of(8) {
            for y in 0..h as usize {
                d[y * stride + stride - 1] &= 0xffu8 << (8 - w % 8);
            }
        }
        Page::new(w, h, f, d).unwrap()
    }

    #[test]
    fn header_layout_is_the_cups_one() {
        let p = test_page(100, 50, PixelFormat::Rgb8);
        let mut j = job(Duplex::Long);
        j.copies = 3;
        let h = PwgHeader::for_page(&j, &p, SheetBack::Normal, false, 0).unwrap();
        let b = h.to_bytes();
        assert_eq!(b.len(), 1796);
        assert_eq!(&b[0..9], b"PwgRaster");
        let u = |o: usize| u32::from_be_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
        assert_eq!((u(272), u(276), u(280), u(340), u(352), u(356)), (1, 300, 300, 3, 595, 842));
        assert_eq!((u(372), u(376), u(384), u(388), u(392), u(400), u(420)), (100, 50, 8, 24, 300, 19, 3));
        assert_eq!((u(452 + 4), u(452 + 8), u(452 + 28)), (1, 1, 0xff_ffff));
        assert_eq!(&b[1732..1748], b"iso_a4_210x297mm");
        assert_eq!(PwgHeader::from_bytes(&b).unwrap(), h);
    }

    #[test]
    fn pwg_round_trip_all_formats() {
        for f in [PixelFormat::Mono1, PixelFormat::Gray8, PixelFormat::Rgb8] {
            for (w, hh) in [(1u32, 1u32), (7, 3), (8, 8), (101, 40), (300, 2)] {
                let pages = vec![test_page(w, hh, f), test_page(w, hh, f)];
                let mut out = Vec::new();
                write_pwg(&mut out, &job(Duplex::Off), SheetBack::Normal, pages.len(), crate::ok_pages(&pages))
                    .unwrap();
                let dec = read_pwg(&out, 1 << 24).unwrap();
                assert_eq!(dec.len(), 2);
                assert_eq!(dec[0].rows, pages[0].data, "{f:?} {w}x{hh}");
                assert_eq!(dec[1].header.width, w);
            }
        }
    }

    #[test]
    fn duplex_back_side_is_transformed_and_marked() {
        let front = test_page(40, 30, PixelFormat::Gray8);
        let back_p = test_page(40, 30, PixelFormat::Gray8);
        let mut out = Vec::new();
        write_pwg(
            &mut out,
            &job(Duplex::Long),
            SheetBack::Flipped,
            2,
            crate::ok_pages(&[front.clone(), back_p.clone()]),
        )
        .unwrap();
        let dec = read_pwg(&out, 1 << 24).unwrap();
        assert_eq!((dec[0].header.cross_feed_transform, dec[0].header.feed_transform), (1, 1));
        assert_eq!((dec[1].header.cross_feed_transform, dec[1].header.feed_transform), (1, -1));
        assert_eq!(dec[0].rows, front.data);
        assert_eq!(dec[1].rows, crate::convert::flip_vertical(&back_p).data);
        assert!(dec[0].header.duplex && !dec[0].header.tumble);
    }

    #[test]
    fn urf_matches_the_cups_header_bytes() {
        let p = test_page(4961, 2, PixelFormat::Gray8);
        let mut j = job(Duplex::Long);
        j.dpi_x = 600;
        j.dpi_y = 600;
        let h = urf_page_header(&j, &p).unwrap();
        // the 32 bytes of libcupsfilters' urf_test_file_4pg.urf (duplex, 600 dpi, 4961 wide) except the height
        assert_eq!(&h[..4], [8, 0, 3, 4]);
        let mut o = Vec::new();
        write_urf(&mut o, &j, 1, crate::ok_pages(std::slice::from_ref(&p))).unwrap();
        assert_eq!(&o[..8], b"UNIRAST\0");
        assert_eq!(&o[8..12], [0, 0, 0, 1]);
        let (n, pages) = read_urf(&o, 1 << 24).unwrap();
        assert_eq!((n, pages.len(), pages[0].width, pages[0].dpi), (1, 1, 4961, 600));
        assert_eq!(pages[0].rows, p.data);
        let rgb = test_page(10, 10, PixelFormat::Rgb8);
        let h = urf_page_header(&j, &rgb).unwrap();
        assert_eq!((h[0], h[1]), (24, 1));
        assert!(urf_page_header(&j, &test_page(8, 8, PixelFormat::Mono1)).is_err());
    }

    #[test]
    fn bad_input_is_refused() {
        let mut o = Vec::new();
        assert!(write_pwg(&mut o, &job(Duplex::Off), SheetBack::Normal, 0, crate::ok_pages(&[])).is_err());
        assert!(read_pwg(b"nope", 100).is_err());
        assert!(read_urf(b"UNIRAST\0\0\0\0\x01\x08", 100).is_err());
        let mut j = job(Duplex::Off);
        j.dpi_y = 600;
        assert!(write_urf(&mut o, &j, 1, crate::ok_pages(&[test_page(2, 2, PixelFormat::Gray8)])).is_err());
    }
}
