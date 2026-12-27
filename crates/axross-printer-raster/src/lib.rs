//! axross-printer raster: the pure page encoders (no I/O besides a `Write`
//! sink, no unsafe). Pixel data comes in as [`Page`]s and goes out as PWG
//! Raster, Apple URF, PCLm, PCL XL, PCL 5 or PostScript.
//!
//! Sources of the constants (docs/DESIGN.md 4.4): PWG Raster and URF follow
//! CUPS' `cups/raster-stream.c` (Apache-2.0) and are tested byte-exact
//! against its reference file; PCL XL tags follow the public-domain
//! PCLParaphernalia tables; PCL 5, PostScript and PCLm are written from the
//! public format descriptions and checked with the decoders in this crate.
#![forbid(unsafe_code)]

#[macro_use]
extern crate axross_printer_core;

pub mod convert;
pub mod packbits;
pub mod pcl5;
pub mod pclm;
pub mod pclxl;
pub mod ps;
pub mod pwg;

use axross_printer_core::job::Duplex;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    Gray8,
    Rgb8,
    /// 1 bit per pixel, most significant bit first, 1 = black.
    Mono1,
}

impl PixelFormat {
    pub fn bits_per_pixel(self) -> u32 {
        match self {
            PixelFormat::Gray8 => 8,
            PixelFormat::Rgb8 => 24,
            PixelFormat::Mono1 => 1,
        }
    }
}

/// One page of pixels, rows tightly packed (each row padded to whole bytes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
    pub data: Vec<u8>,
}

impl Page {
    pub fn stride_of(width: u32, format: PixelFormat) -> usize {
        (width as usize * format.bits_per_pixel() as usize).div_ceil(8)
    }

    pub fn stride(&self) -> usize {
        Self::stride_of(self.width, self.format)
    }

    /// A blank (white) page.
    pub fn blank(width: u32, height: u32, format: PixelFormat) -> Page {
        let stride = Self::stride_of(width, format);
        let fill = if format == PixelFormat::Mono1 { 0x00 } else { 0xff };
        Page { width, height, format, data: vec![fill; stride * height as usize] }
    }

    pub fn new(width: u32, height: u32, format: PixelFormat, data: Vec<u8>) -> Result<Page> {
        let want = Self::stride_of(width, format).checked_mul(height as usize).ok_or("page too large")?;
        if data.len() != want || width == 0 || height == 0 {
            return Err(format!("page data is {} bytes, {}x{} needs {want}", data.len(), width, height));
        }
        Ok(Page { width, height, format, data })
    }

    pub fn row(&self, y: u32) -> &[u8] {
        let s = self.stride();
        &self.data[y as usize * s..(y as usize + 1) * s]
    }
}

/// What the encoders need to know about the sheet and the job.
#[derive(Clone, Debug, PartialEq)]
pub struct JobSpec {
    pub dpi_x: u32,
    pub dpi_y: u32,
    /// The media size in points (1/72 inch).
    pub media_pt: (u32, u32),
    /// PWG media name (`iso_a4_210x297mm`).
    pub media_name: String,
    pub duplex: Duplex,
    pub copies: u32,
    /// IPP print-quality (3 draft, 4 normal, 5 high).
    pub quality: u32,
    pub media_type: String,
}

impl JobSpec {
    pub fn new(dpi: u32, media_pt: (u32, u32), media_name: &str) -> JobSpec {
        JobSpec {
            dpi_x: dpi,
            dpi_y: dpi,
            media_pt,
            media_name: media_name.to_string(),
            duplex: Duplex::Off,
            copies: 1,
            quality: 4,
            media_type: String::new(),
        }
    }
}

pub type Result<T> = std::result::Result<T, String>;

/// A slice of pages as the iterator the encoders take (tests and callers
/// that already hold every page).
pub fn ok_pages(p: &[Page]) -> impl Iterator<Item = Result<Page>> + '_ {
    p.iter().cloned().map(Ok)
}
