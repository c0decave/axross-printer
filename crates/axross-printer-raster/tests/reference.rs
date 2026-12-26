//! Byte-exact checks against files CUPS itself wrote (see fixtures/README.txt).

use axross_printer_raster::packbits;
use axross_printer_raster::pwg::{HEADER_LEN, PwgHeader, read_pwg};
use std::io::Read;

fn gunzip(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(b).read_to_end(&mut out).unwrap();
    out
}

fn check(gz: &[u8], bpp_expected: u32) {
    let file = gunzip(gz);
    assert_eq!(&file[..4], b"RaS2");
    // 1) our header struct covers every non-zero byte CUPS wrote
    let raw_header = &file[4..4 + HEADER_LEN];
    let h = PwgHeader::from_bytes(raw_header).unwrap();
    assert_eq!(h.bits_per_pixel, bpp_expected);
    assert_eq!(&h.to_bytes()[..], raw_header, "header differs from CUPS' bytes");
    // 2) decode with the reference decoder, re-encode: identical bytes
    let pages = read_pwg(&file, 1 << 28).unwrap();
    assert_eq!(pages.len(), 1);
    let bpp = (h.bits_per_pixel as usize).div_ceil(8);
    let mut enc = Vec::new();
    packbits::encode_page(&pages[0].rows, h.bytes_per_line as usize, h.height as usize, bpp, &mut enc);
    assert_eq!(enc.len(), file.len() - 4 - HEADER_LEN, "row data length differs");
    assert!(enc == file[4 + HEADER_LEN..], "row data differs from CUPS' bytes");
}

#[test]
fn a4_300dpi_black_1_is_byte_identical_to_cups() {
    check(include_bytes!("fixtures/onepage-a4-300-black-1.pwg.gz"), 1);
}

#[test]
fn a4_150dpi_rgb_24bit_is_byte_identical_to_cups() {
    check(include_bytes!("fixtures/onepage-a4-adobe-rgb-8-150dpi.pwg.gz"), 24);
}

/// Local only: libcupsfilters' urf_test_file_4pg.urf (17 MB, not stored here).
/// AXP_REF_URF=/path/to/urf_test_file_4pg.urf cargo test -p axross-printer-raster -- --ignored urf
#[test]
#[ignore]
fn urf_reference_file_is_byte_identical() {
    let Ok(path) = std::env::var("AXP_REF_URF") else { return };
    let file = std::fs::read(path).unwrap();
    let (count, pages) = axross_printer_raster::pwg::read_urf(&file, 1 << 30).unwrap();
    assert_eq!(pages.len(), 4, "count in file: {count}");
    // our own header builder gives the file's first page header
    let mut job = axross_printer_raster::JobSpec::new(600, (595, 842), "iso_a4_210x297mm");
    job.quality = 0;
    let page = axross_printer_raster::Page::new(
        pages[0].width,
        pages[0].height,
        axross_printer_raster::PixelFormat::Gray8,
        pages[0].rows.clone(),
    )
    .unwrap();
    assert_eq!(axross_printer_raster::pwg::urf_page_header(&job, &page).unwrap()[..], file[12..44]);
    // the whole re-encoded stream
    let mut out = Vec::new();
    out.extend_from_slice(&file[..12]);
    let mut pos = 12;
    for p in &pages {
        out.extend_from_slice(&file[pos..pos + 32]);
        let bpp = (p.bpp / 8) as usize;
        packbits::encode_page(&p.rows, p.width as usize * bpp, p.height as usize, bpp, &mut out);
        pos = out.len();
    }
    assert_eq!(out.len(), file.len());
    assert!(out == file, "re-encoded URF differs from the CUPS file");
}
