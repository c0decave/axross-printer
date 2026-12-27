//! Cross-check of the encoders against an INDEPENDENT decoder: the files go to
//! `scripts/xcheck/xcheck.py`, which decodes them with Python's standard
//! library only (it shares no code with the encoders) and compares the pixels.
//! Covers PostScript, PCLm, PCL 5 and PCL XL (PWG Raster and URF have the
//! byte-exact test against CUPS in reference.rs). Skipped, loudly, when
//! `python3` is not installed AND `AXP_XCHECK_SKIP=1` is set outside CI
//! (otherwise it fails).

use axross_printer_raster::pclm::{Compression, PclmOptions, write_pclm};
use axross_printer_raster::{JobSpec, Page, PixelFormat};
use std::fmt::Write as _;
use std::process::Command;

fn page(w: u32, h: u32, f: PixelFormat, seed: u32) -> Page {
    let n = Page::stride_of(w, f) * h as usize;
    let mut s = seed | 1;
    let mut data: Vec<u8> = (0..n)
        .map(|i| {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            // runs (compressible) and noise (not)
            if (i / 37) % 3 == 0 { 0xff } else { (s >> 8) as u8 }
        })
        .collect();
    if f == PixelFormat::Mono1 && !w.is_multiple_of(8) {
        let stride = Page::stride_of(w, f);
        for r in 0..h as usize {
            data[r * stride + stride - 1] &= 0xffu8 << (8 - w % 8);
        }
    }
    Page::new(w, h, f, data).unwrap()
}

fn ok(p: &[Page]) -> Vec<Result<Page, String>> {
    p.iter().cloned().map(Ok).collect()
}

fn fname(f: PixelFormat) -> &'static str {
    match f {
        PixelFormat::Rgb8 => "rgb",
        PixelFormat::Gray8 => "gray",
        PixelFormat::Mono1 => "mono",
    }
}

/// A Python that really runs (a Windows Store alias stub starts and fails).
fn find_python() -> Option<&'static str> {
    ["python3", "python"]
        .into_iter()
        .find(|p| Command::new(p).arg("--version").output().is_ok_and(|o| o.status.success()))
}

/// The checker needs Python. A missing Python FAILS the test (a green CI run
/// must never contain a cross-check that did not run); only on a developer's
/// machine, outside CI, `AXP_XCHECK_SKIP=1` skips it, loudly.
fn python() -> Option<&'static str> {
    if let Some(p) = find_python() {
        return Some(p);
    }
    let in_ci = std::env::var_os("CI").is_some_and(|v| !v.is_empty());
    if !in_ci && std::env::var_os("AXP_XCHECK_SKIP").is_some_and(|v| v == "1") {
        eprintln!("XCHECK SKIPPED: no python3, AXP_XCHECK_SKIP=1");
        return None;
    }
    panic!(
        "the cross-check needs python3 (or python) on the PATH{}",
        if in_ci { " (CI: it is never skipped)" } else { "; set AXP_XCHECK_SKIP=1 to skip it on this machine" }
    );
}

fn run_checker(py: &str, dir: &std::path::Path) -> (bool, String) {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/xcheck/xcheck.py");
    let out = Command::new(py).arg("-I").arg(script).arg(dir).output().unwrap();
    (out.status.success(), String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr))
}

/// Write the encoder output of all formats into `dir`; returns the manifest.
fn build(dir: &std::path::Path) -> String {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).unwrap();
    let mut manifest = String::new();
    let mut add = |kind: &str, name: &str, data: &[u8], pages: &[Page], extra: String| {
        std::fs::write(dir.join(name), data).unwrap();
        for (i, p) in pages.iter().enumerate() {
            std::fs::write(dir.join(format!("{name}.p{i}.raw")), &p.data).unwrap();
        }
        let p0 = &pages[0];
        writeln!(manifest, "{kind} {name} {} {} {} {} {extra}", p0.width, p0.height, fname(p0.format), pages.len())
            .unwrap();
    };
    let job = |dpi: u32, copies: u32| {
        let mut j = JobSpec::new(dpi, (595, 842), "iso_a4_210x297mm");
        j.copies = copies;
        j
    };
    for (w, h) in [(1u32, 1u32), (37, 11), (200, 130), (97, 41)] {
        for f in [PixelFormat::Gray8, PixelFormat::Rgb8, PixelFormat::Mono1] {
            let pages = vec![page(w, h, f, w * 7 + h), page(w, h, f, w * 13 + h + 1)];
            let tag = format!("{w}x{h}-{}", fname(f));
            let mut v = Vec::new();
            axross_printer_raster::ps::write_ps(&mut v, &job(300, 2), pages.len(), ok(&pages)).unwrap();
            add("ps", &format!("{tag}.ps"), &v, &pages, "595,842,2".into());
            let mut v = Vec::new();
            axross_printer_raster::pclxl::write_pclxl(&mut v, &job(600, 1), ok(&pages)).unwrap();
            add("pclxl", &format!("{tag}.xl"), &v, &pages, "600".into());
            if f == PixelFormat::Mono1 {
                for dpi in [300u32, 600] {
                    let mut v = Vec::new();
                    axross_printer_raster::pcl5::write_pcl5(&mut v, &job(dpi, 3), ok(&pages)).unwrap();
                    add("pcl5", &format!("{tag}-{dpi}.pcl"), &v, &pages, format!("{dpi},3"));
                }
            } else {
                for (c, cn) in [(Compression::Flate, "flate"), (Compression::Rle, "rle"), (Compression::Jpeg, "jpeg")] {
                    let mut v = Vec::new();
                    let o = PclmOptions { strip_height: 16, compression: c, jpeg_quality: 85 };
                    write_pclm(&mut v, &job(300, 1), ok(&pages), &o).unwrap();
                    add("pclm", &format!("{tag}-{cn}.pclm"), &v, &pages, format!("{cn},300,595,842"));
                }
            }
        }
    }
    std::fs::write(dir.join("manifest.txt"), &manifest).unwrap();
    manifest
}

#[test]
fn encoders_agree_with_an_independent_decoder() {
    let Some(py) = python() else {
        eprintln!("XCHECK SKIPPED: no python3 on this machine");
        return;
    };
    let dir = std::env::temp_dir().join(format!("axp-xcheck-{}", std::process::id()));
    build(&dir);
    let (ok, text) = run_checker(py, &dir);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok, "the independent decoder disagrees:\n{text}");
    let last = text.lines().last().unwrap_or("");
    println!("{last}");
    assert!(last.starts_with("XCHECK OK"), "{text}");
}

/// The checker is not a rubber stamp: a wrong pixel, and a damaged stream, fail it.
#[test]
fn the_independent_decoder_notices_damage() {
    let Some(py) = python() else { return };
    let dir = std::env::temp_dir().join(format!("axp-xcheck-neg-{}", std::process::id()));
    let manifest = build(&dir);
    let mut seen = std::collections::BTreeSet::new();
    for line in manifest.lines() {
        let f: Vec<&str> = line.split(' ').collect();
        let kind = f[0];
        // the lossless variants only (JPEG strips are not compared pixel by pixel)
        if f[1].ends_with("-jpeg.pclm") || !seen.insert(kind.to_string()) || f[2] == "1" {
            continue;
        }
        std::fs::write(dir.join("manifest.txt"), format!("{line}\n")).unwrap();
        // 1. the expected pixels differ
        let raw = dir.join(format!("{}.p0.raw", f[1]));
        let orig = std::fs::read(&raw).unwrap();
        let mut bad = orig.clone();
        let mid = bad.len() / 2;
        bad[mid] ^= 0x55;
        std::fs::write(&raw, &bad).unwrap();
        let (ok, text) = run_checker(py, &dir);
        assert!(!ok, "{kind}: a wrong pixel was not noticed:\n{text}");
        std::fs::write(&raw, &orig).unwrap();
        let (ok, text) = run_checker(py, &dir);
        assert!(ok, "{kind}: the untouched file fails:\n{text}");
        // 2. a damaged stream
        let file = dir.join(f[1]);
        let data = std::fs::read(&file).unwrap();
        let mut dmg = data.clone();
        let at = match kind {
            "ps" => data.windows(5).position(|w| w == b"axa f").unwrap() + 1, // the flush goes missing
            "pclm" => 3,                                                      // the header line
            "pcl5" => 6,                                                      // inside the setup commands
            _ => 8,                                                           // the header line of the stream
        };
        dmg[at] = b'Z';
        std::fs::write(&file, &dmg).unwrap();
        let (ok, text) = run_checker(py, &dir);
        assert!(!ok, "{kind}: a damaged stream was not noticed:\n{text}");
    }
    assert_eq!(seen.len(), 4, "{seen:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
