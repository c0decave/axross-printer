//! Colour conversion and halftoning: RGB to gray, gray to 1-bit (ordered
//! dither), and the back-side flips of duplex raster.

use crate::{Page, PixelFormat};

/// Rec. 601 luma in integer maths.
#[inline]
pub fn luma(r: u8, g: u8, b: u8) -> u8 {
    ((299 * r as u32 + 587 * g as u32 + 114 * b as u32 + 500) / 1000) as u8
}

pub fn to_gray(p: &Page) -> Page {
    match p.format {
        PixelFormat::Gray8 => p.clone(),
        PixelFormat::Rgb8 => {
            let data = p.data.chunks_exact(3).map(|c| luma(c[0], c[1], c[2])).collect();
            Page { width: p.width, height: p.height, format: PixelFormat::Gray8, data }
        }
        PixelFormat::Mono1 => {
            let mut data = Vec::with_capacity(p.width as usize * p.height as usize);
            for y in 0..p.height {
                let row = p.row(y);
                for x in 0..p.width as usize {
                    data.push(if row[x / 8] & (0x80 >> (x % 8)) != 0 { 0 } else { 255 });
                }
            }
            Page { width: p.width, height: p.height, format: PixelFormat::Gray8, data }
        }
    }
}

const BAYER8: [[u8; 8]; 8] = [
    [0, 32, 8, 40, 2, 34, 10, 42],
    [48, 16, 56, 24, 50, 18, 58, 26],
    [12, 44, 4, 36, 14, 46, 6, 38],
    [60, 28, 52, 20, 62, 30, 54, 22],
    [3, 35, 11, 43, 1, 33, 9, 41],
    [51, 19, 59, 27, 49, 17, 57, 25],
    [15, 47, 7, 39, 13, 45, 5, 37],
    [63, 31, 55, 23, 61, 29, 53, 21],
];

/// Gray (or RGB) to 1 bit, 1 = black, with an 8x8 ordered dither. Pure
/// black and pure white pass through unchanged, so text stays crisp.
pub fn to_mono(p: &Page) -> Page {
    if p.format == PixelFormat::Mono1 {
        return p.clone();
    }
    let g = to_gray(p);
    let stride = Page::stride_of(g.width, PixelFormat::Mono1);
    let mut data = vec![0u8; stride * g.height as usize];
    for y in 0..g.height as usize {
        let row = &g.data[y * g.width as usize..(y + 1) * g.width as usize];
        for (x, &v) in row.iter().enumerate() {
            // threshold in 1..=254 so 0 is always black and 255 always white
            let t = (BAYER8[y & 7][x & 7] as u16 * 4 + 2).clamp(1, 254) as u8;
            if v < t {
                data[y * stride + x / 8] |= 0x80 >> (x % 8);
            }
        }
    }
    Page { width: g.width, height: g.height, format: PixelFormat::Mono1, data }
}

/// Rotate by 180 degrees (the back side of a duplex sheet on some printers).
pub fn rotate180(p: &Page) -> Page {
    let mut out = Page::blank(p.width, p.height, p.format);
    for y in 0..p.height {
        let src = p.row(y);
        let dy = (p.height - 1 - y) as usize;
        let stride = p.stride();
        let dst = &mut out.data[dy * stride..(dy + 1) * stride];
        match p.format {
            PixelFormat::Gray8 => {
                for x in 0..p.width as usize {
                    dst[p.width as usize - 1 - x] = src[x];
                }
            }
            PixelFormat::Rgb8 => {
                for x in 0..p.width as usize {
                    let d = (p.width as usize - 1 - x) * 3;
                    dst[d..d + 3].copy_from_slice(&src[x * 3..x * 3 + 3]);
                }
            }
            PixelFormat::Mono1 => {
                for x in 0..p.width as usize {
                    if src[x / 8] & (0x80 >> (x % 8)) != 0 {
                        let d = p.width as usize - 1 - x;
                        dst[d / 8] |= 0x80 >> (d % 8);
                    }
                }
            }
        }
    }
    out
}

/// Flip top to bottom.
pub fn flip_vertical(p: &Page) -> Page {
    let mut out = p.clone();
    let s = p.stride();
    for y in 0..p.height as usize {
        let d = p.height as usize - 1 - y;
        out.data[d * s..(d + 1) * s].copy_from_slice(&p.data[y * s..(y + 1) * s]);
    }
    out
}

/// Flip left to right.
pub fn flip_horizontal(p: &Page) -> Page {
    rotate180(&flip_vertical(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn luma_extremes() {
        assert_eq!(luma(0, 0, 0), 0);
        assert_eq!(luma(255, 255, 255), 255);
        assert!(luma(255, 0, 0) < luma(0, 255, 0));
    }

    #[test]
    fn dither_keeps_black_and_white_and_makes_grays_in_between() {
        let w = 64;
        let mut d = vec![255u8; w * 8];
        for x in 0..w {
            d[x] = 0;
        }
        for x in 0..w {
            d[w * 2 + x] = 128;
        }
        let g = Page::new(w as u32, 8, PixelFormat::Gray8, d).unwrap();
        let m = to_mono(&g);
        assert!(m.row(0).iter().all(|b| *b == 0xff));
        assert!(m.row(1).iter().all(|b| *b == 0x00));
        let ones: u32 = m.row(2).iter().map(|b| b.count_ones()).sum();
        assert!((20..=44).contains(&ones), "mid gray gives about half black dots, got {ones}");
    }

    #[test]
    fn rotate_twice_is_identity() {
        for f in [PixelFormat::Gray8, PixelFormat::Rgb8, PixelFormat::Mono1] {
            let (w, h) = (13u32, 5u32);
            let data: Vec<u8> = (0..Page::stride_of(w, f) * h as usize).map(|i| (i * 37 % 251) as u8).collect();
            let mut p = Page::new(w, h, f, data).unwrap();
            if f == PixelFormat::Mono1 {
                // clear the padding bits of each row
                let s = p.stride();
                for y in 0..h as usize {
                    p.data[y * s + s - 1] &= 0xff << (8 * s as u32 - w);
                }
            }
            assert_eq!(rotate180(&rotate180(&p)), p, "{f:?}");
            assert_eq!(flip_vertical(&flip_vertical(&p)), p);
            assert_eq!(flip_horizontal(&flip_horizontal(&p)), p);
        }
    }

    #[test]
    fn page_validation() {
        assert!(Page::new(10, 10, PixelFormat::Gray8, vec![0; 99]).is_err());
        assert!(Page::new(0, 10, PixelFormat::Gray8, vec![]).is_err());
        assert!(Page::new(10, 10, PixelFormat::Rgb8, vec![0; 300]).is_ok());
    }
}
