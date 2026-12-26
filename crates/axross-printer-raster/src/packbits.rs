//! The PWG/URF row coding: a line-repeat byte (identical lines, up to 256),
//! then modified PackBits over whole pixels (`bpp` bytes). Written from the
//! CUPS writer's behaviour (`cups_raster_write` in cups/raster-stream.c) so
//! the output is byte-identical to it.

/// Encode one line (`row.len()` a multiple of `bpp`) with `repeat` identical
/// lines (1..=256).
pub fn encode_line(row: &[u8], bpp: usize, repeat: usize, out: &mut Vec<u8>) {
    debug_assert!((1..=256).contains(&repeat) && bpp >= 1 && row.len().is_multiple_of(bpp) && !row.is_empty());
    out.push((repeat - 1) as u8);
    let n = row.len() / bpp;
    let px = |i: usize| &row[i * bpp..(i + 1) * bpp];
    let mut i = 0;
    while i < n {
        let start = i;
        i += 1;
        if i == n {
            // a single pixel at the end
            out.push(0);
            out.extend_from_slice(px(start));
        } else if px(start) == px(i) {
            // a run of repeating pixels
            let mut count = 2;
            while count < 128 && i + 1 < n && px(i) == px(i + 1) {
                count += 1;
                i += 1;
            }
            out.push((count - 1) as u8);
            out.extend_from_slice(px(i));
            i += 1;
        } else {
            // a run of non-repeating pixels
            let mut count = 1;
            while count < 128 && i + 1 < n && px(i) != px(i + 1) {
                count += 1;
                i += 1;
            }
            if i + 1 >= n && count < 128 {
                count += 1;
                i += 1;
            }
            out.push((257 - count) as u8);
            out.extend_from_slice(&row[start * bpp..(start + count) * bpp]);
        }
    }
}

/// Encode a whole page: consecutive identical lines are folded (max 256).
pub fn encode_page(data: &[u8], stride: usize, height: usize, bpp: usize, out: &mut Vec<u8>) {
    let mut y = 0;
    while y < height {
        let row = &data[y * stride..(y + 1) * stride];
        let mut count = 1;
        while count < 256 && y + count < height && &data[(y + count) * stride..(y + count + 1) * stride] == row {
            count += 1;
        }
        encode_line(row, bpp, count, out);
        y += count;
    }
}

/// The reference decoder (an independent reader of the format, used by the
/// tests and by `axross-printer --verify`): `height` lines of `stride` bytes.
/// Bounded by `max_bytes` of output.
pub fn decode_page(
    src: &[u8],
    stride: usize,
    height: usize,
    bpp: usize,
    max_bytes: usize,
) -> Result<(Vec<u8>, usize), String> {
    if stride == 0 || bpp == 0 || !stride.is_multiple_of(bpp) || stride.saturating_mul(height) > max_bytes {
        return Err("raster dimensions out of range".into());
    }
    let mut out = Vec::with_capacity(stride * height);
    let mut pos = 0usize;
    let mut line = Vec::with_capacity(stride);
    while out.len() < stride * height {
        let rep = *src.get(pos).ok_or("raster data ends inside a page")? as usize + 1;
        pos += 1;
        line.clear();
        while line.len() < stride {
            let c = *src.get(pos).ok_or("raster data ends inside a line")?;
            pos += 1;
            if c < 128 {
                let n = (c as usize + 1) * bpp;
                let px = src.get(pos..pos + bpp).ok_or("raster data ends inside a pixel")?;
                pos += bpp;
                if line.len() + n > stride {
                    return Err("a run goes past the end of its line".into());
                }
                for _ in 0..=c as usize {
                    line.extend_from_slice(px);
                }
            } else {
                let n = (257 - c as usize) * bpp;
                let lit = src.get(pos..pos + n).ok_or("raster data ends inside a literal run")?;
                pos += n;
                if line.len() + n > stride {
                    return Err("a literal run goes past the end of its line".into());
                }
                line.extend_from_slice(lit);
            }
        }
        for _ in 0..rep {
            if out.len() >= stride * height {
                return Err("line repeat goes past the end of the page".into());
            }
            out.extend_from_slice(&line);
        }
    }
    Ok((out, pos))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(row: &[u8], bpp: usize) {
        let mut enc = Vec::new();
        encode_line(row, bpp, 1, &mut enc);
        let (dec, used) = decode_page(&enc, row.len(), 1, bpp, 1 << 20).unwrap();
        assert_eq!(dec, row, "bpp {bpp} row {row:?}");
        assert_eq!(used, enc.len());
    }

    #[test]
    fn known_encodings() {
        let mut o = Vec::new();
        encode_line(&[7, 7, 7, 7], 1, 1, &mut o);
        assert_eq!(o, [0, 3, 7]);
        o.clear();
        encode_line(&[1, 2, 3], 1, 1, &mut o);
        assert_eq!(o, [0, 254, 1, 2, 3]);
        o.clear();
        encode_line(&[5], 1, 3, &mut o);
        assert_eq!(o, [2, 0, 5]);
        o.clear();
        encode_line(&[1, 1, 2, 3], 1, 1, &mut o);
        assert_eq!(o, [0, 1, 1, 255, 2, 3]);
        o.clear();
        // 3-byte pixels
        encode_line(&[1, 2, 3, 1, 2, 3, 9, 9, 9], 3, 1, &mut o);
        assert_eq!(o, [0, 1, 1, 2, 3, 0, 9, 9, 9]);
    }

    #[test]
    fn round_trips_of_corner_cases() {
        for bpp in [1usize, 2, 3, 6] {
            for n in [1usize, 2, 3, 127, 128, 129, 130, 255, 256, 257, 300] {
                // all equal
                round_trip(&vec![42; n * bpp], bpp);
                // all different
                let diff: Vec<u8> =
                    (0..n * bpp).map(|i| (i / bpp * 7 + i % bpp) as u8 ^ ((i / bpp / 256) as u8 * 31)).collect();
                round_trip(&diff, bpp);
                // alternating runs
                let mix: Vec<u8> =
                    (0..n * bpp).map(|i| if (i / bpp / 5) % 2 == 0 { 9 } else { (i / bpp) as u8 }).collect();
                round_trip(&mix, bpp);
            }
        }
    }

    #[test]
    fn exactly_128_run_and_literal_boundaries() {
        let mut row = vec![1u8; 128];
        row.push(2);
        round_trip(&row, 1);
        let lit: Vec<u8> = (0..128u32).map(|i| (i * 3 % 256) as u8).collect();
        round_trip(&lit, 1);
        let mut o = Vec::new();
        encode_line(&vec![5u8; 300], 1, 1, &mut o);
        assert_eq!(&o[..3], [0, 127, 5]);
    }

    #[test]
    fn pages_fold_repeated_lines() {
        let stride = 4;
        let mut data = Vec::new();
        for _ in 0..600 {
            data.extend_from_slice(&[1, 1, 1, 1]);
        }
        data.extend_from_slice(&[1, 2, 3, 4]);
        let mut enc = Vec::new();
        encode_page(&data, stride, 601, 1, &mut enc);
        // 256 + 256 + 88 identical lines, then the odd one
        assert_eq!(enc[0], 255);
        let (dec, _) = decode_page(&enc, stride, 601, 1, 1 << 20).unwrap();
        assert_eq!(dec, data);
    }

    #[test]
    fn decoder_is_bounded_and_does_not_panic() {
        assert!(decode_page(&[0, 200], 4, 1, 1, 100).is_err());
        assert!(decode_page(&[], 4, 1, 1, 100).is_err());
        assert!(decode_page(&[0, 0, 1], 100, 1, 1, 10).is_err());
        let mut seed = 3u32;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        for _ in 0..20000 {
            let n = rnd() as usize % 64;
            let b: Vec<u8> = (0..n).map(|_| rnd() as u8).collect();
            let _ = decode_page(&b, 1 + rnd() as usize % 50, 1 + rnd() as usize % 4, 1, 1 << 16);
        }
    }
}
