//! The passthrough scanner against a corpus of normal printer data, to
//! measure its false positives (docs/SCANNER.md), and against the files it
//! is meant to stop.
//!
//! The "clean" corpus is made of
//!   * output of OUR OWN encoders (PostScript, PCL 5, PCL XL, PWG Raster, URF,
//!     PCLm), in all pixel formats, with noisy pixel data (random bytes are the
//!     worst case for a scanner that looks for escape sequences), with and
//!     without a PJL frame;
//!   * typical driver headers and programs written by hand from public
//!     documentation: HP PCL/PJL job framing, Ghostscript's ljet4 prolog, CUPS
//!     `pstops` and the Adobe Level 2 `setpagedevice` features, poppler's
//!     `pdftops` style (procsets, `currentfile /ASCII85Decode filter` images),
//!     cairo's PostScript surface style, plain text PostScript, and PostScript
//!     that PRINTS the words "run", "token" and "exec" as text;
//!   * PDFs and plain text.
//!
//! The "by design" corpus is the files the scanner refuses although they are
//! normal in the wild (embedded Type 1 fonts through `eexec`, `cvx exec`
//! prologs of Ghostscript's `ps2write`, `statusdict ... put`): the documented
//! false positives, measured here as well.

use axross_printer_engine::scan::scan;
use axross_printer_raster::pclm::{PclmOptions, write_pclm};
use axross_printer_raster::pwg::{SheetBack, write_pwg, write_urf};
use axross_printer_raster::{JobSpec, Page, PixelFormat};
use axross_printer_raw::pjl::PjlJob;
use axross_printer_testkit::{report_pdf, sample_pdf};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u8 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 24) as u8
    }
}

fn noisy(w: u32, h: u32, f: PixelFormat, seed: u64, noise: bool) -> Page {
    let n = Page::stride_of(w, f) * h as usize;
    let mut r = Rng(seed | 1);
    let data = (0..n)
        .map(|i| {
            if noise {
                r.next()
            } else if i % 50 < 20 {
                255
            } else {
                (i * 7 % 256) as u8
            }
        })
        .collect();
    Page::new(w, h, f, data).unwrap()
}

fn pages(f: PixelFormat, seed: u64, noise: bool) -> Vec<Page> {
    vec![noisy(240, 300, f, seed, noise), noisy(97, 41, f, seed + 1, noise)]
}

fn ok(p: &[Page]) -> Vec<Result<Page, String>> {
    p.iter().cloned().map(Ok).collect()
}

fn job(dpi: u32) -> JobSpec {
    let mut j = JobSpec::new(dpi, (595, 842), "iso_a4_210x297mm");
    j.copies = 2;
    j
}

fn own_encoders() -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    for (si, noise) in [false, true].into_iter().enumerate() {
        for f in [PixelFormat::Gray8, PixelFormat::Rgb8, PixelFormat::Mono1] {
            let p = pages(f, 11 + si as u64 * 100, noise);
            let tag = format!("{f:?}-noise{noise}");
            let mut v = Vec::new();
            axross_printer_raster::ps::write_ps(&mut v, &job(300), p.len(), ok(&p)).unwrap();
            out.push((format!("ps-{tag}"), v));
            let mut v = Vec::new();
            axross_printer_raster::pclxl::write_pclxl(&mut v, &job(600), ok(&p)).unwrap();
            out.push((format!("pclxl-{tag}"), v));
            let mut v = Vec::new();
            write_pwg(&mut v, &job(300), SheetBack::default(), p.len(), ok(&p)).unwrap();
            out.push((format!("pwg-{tag}"), v));
            if f != PixelFormat::Mono1 {
                let mut v = Vec::new();
                write_urf(&mut v, &job(300), p.len(), ok(&p)).unwrap();
                out.push((format!("urf-{tag}"), v));
                let mut v = Vec::new();
                write_pclm(&mut v, &job(300), ok(&p), &PclmOptions::default()).unwrap();
                out.push((format!("pclm-{tag}"), v));
            } else {
                for dpi in [300, 600] {
                    let mut v = Vec::new();
                    axross_printer_raster::pcl5::write_pcl5(&mut v, &job(dpi), ok(&p)).unwrap();
                    out.push((format!("pcl5-{dpi}-{tag}"), v));
                }
            }
        }
    }
    // with the PJL frame the planner puts around raw jobs
    let framed: Vec<(String, Vec<u8>)> = out
        .iter()
        .filter_map(|(n, d)| {
            let lang = if n.starts_with("ps-") {
                axross_printer_core::Language::PostScript
            } else if n.starts_with("pclxl") {
                axross_printer_core::Language::Pclxl
            } else if n.starts_with("pcl5") {
                axross_printer_core::Language::Pcl
            } else {
                return None;
            };
            let j = PjlJob {
                name: "Report 2026.pdf".into(),
                language: Some(lang),
                copies: Some(2),
                duplex: None,
                paper: Some("A4".into()),
                resolution: Some(600),
            };
            Some((format!("{n}+pjl"), j.wrap(d).unwrap()))
        })
        .collect();
    out.extend(framed);
    out
}

fn hand_written() -> Vec<(&'static str, Vec<u8>)> {
    let mut v: Vec<(&'static str, Vec<u8>)> = Vec::new();
    // HP PCL driver framing (PJL Technical Reference style job header)
    v.push((
        "hp-pcl-driver",
        b"\x1b%-12345X@PJL\r\n@PJL JOB NAME=\"Microsoft Word - report.docx\"\r\n@PJL SET JOBATTR=\"@JOB=report\"\r\n@PJL SET ECONOMODE=OFF\r\n@PJL SET RESOLUTION=600\r\n@PJL SET RET=MEDIUM\r\n@PJL SET DUPLEX=ON\r\n@PJL SET BINDING=LONGEDGE\r\n@PJL SET COPIES=2\r\n@PJL SET PAPER=A4\r\n@PJL SET OUTBIN=UPPER\r\n@PJL SET PAGEPROTECT=AUTO\r\n@PJL SET LPARM:PCL SYMSET=ROMAN8\r\n@PJL COMMENT driver 6.1 generated\r\n@PJL ENTER LANGUAGE=PCL\r\n\x1bE\x1b&u600D\x1b&l26A\x1b&l0O\x1b&l1S\x1b&l0E\x1b*p0x0Y\x1b(10U\x1b(s0p16.67h8.5v0s0b3T\x1b&a10L Hello, printer\r\n\x1b&a1R\x0c\x1bE\x1b%-12345X@PJL EOJ NAME=\"Microsoft Word - report.docx\"\r\n\x1b%-12345X"
            .to_vec(),
    ));
    // a raster block and a soft font download with bytes that look like escapes
    let mut raster = b"\x1bE\x1b&l26A\x1b*t300R\x1b*p0x0Y\x1b*r1A".to_vec();
    let mut r = Rng(99);
    for _ in 0..200 {
        raster.extend_from_slice(b"\x1b*b40W");
        raster.extend((0..40).map(|_| r.next()));
    }
    raster.extend_from_slice(b"\x1b*rC\x1b)s21W\x1b&f6X\x1b*c0F\x1b&b0W%!PS  \x0c\x1bE");
    v.push(("pcl-raster-and-fake-escapes-in-data", raster));
    // Ghostscript ljet4-style start
    v.push((
        "gs-ljet4",
        b"\x1bE\x1b&l0O\x1b&l26A\x1b&l0E\x1b*rB\x1b*r0F\x1b&u600D\x1b*t600R\x1b&l0E\x1b*p0x0Y\x1b*b2M\x1b*r4960S\x1b*r1A\x1b*b0W\x1b*rB\x0c\x1bE\x1b%-12345X"
            .to_vec(),
    ));
    // PCL XL from an HP driver: PJL then the stream header and a few tags
    v.push((
        "pclxl-hp-header",
        b"\x1b%-12345X@PJL SET RESOLUTION=600\r\n@PJL ENTER LANGUAGE=PCLXL\r\n) HP-PCL XL;3;0;Comment: Copyright\r\n\xc0\x03\x00\xf8\x28\xc0\x01\x00\xf8\x25\x41\x21\x00\xc2\x02\x58\x02\x58\xf8\x89\x41\x06\x00\x43\x00\x00\x00\xff\x27\x28\x00\x1b%-12345X@PJL EOJ\r\n\x1b%-12345X"
            .to_vec(),
    ));
    // CUPS pstops / Adobe Level 2 features
    v.push((
        "cups-pstops",
        b"%!PS-Adobe-3.0\n%%BoundingBox: 0 0 595 842\n%%Creator: cups-filters pdftops\n%%LanguageLevel: 2\n%%DocumentData: Clean7Bit\n%%Pages: 1\n%%EndComments\n%%BeginDefaults\n%%ViewingOrientation: 1 0 0 1\n%%EndDefaults\n%%BeginProlog\n/bd{bind def}bind def /m{moveto}bd /l{lineto}bd /sh{show}bd\n%%EndProlog\n%%BeginSetup\n%%BeginFeature: *PageSize A4\n<</PageSize[595 842]/ImagingBBox null>>setpagedevice\n%%EndFeature\n%%BeginFeature: *Duplex DuplexNoTumble\n<</Duplex true/Tumble false>>setpagedevice\n%%EndFeature\n%%BeginFeature: *Resolution 600dpi\n<</HWResolution[600 600]>>setpagedevice\n%%EndFeature\n%%EndSetup\n%%Page: 1 1\n%%BeginPageSetup\n%%EndPageSetup\nsave /Helvetica findfont 12 scalefont setfont 72 720 m (A 100% real page: run the token exec test) sh\nrestore showpage\n%%Trailer\n%%EOF\n\x04"
            .to_vec(),
    ));
    // pdftops-style procsets and an image from the job stream
    v.push((
        "poppler-pdftops-style",
        b"%!PS-Adobe-3.0\n%%Creator: poppler pdftops version 24.02.0\n%%LanguageLevel: 3\n%%DocumentSuppliedResources: (atend)\n%%EndComments\n%%BeginProlog\n%%BeginResource: procset xpdf 3.00 0\n/xpdf 75 dict def xpdf begin\n/pdfDictSize 15 def\n/pdfSetup {\n  3 1 roll 2 array astore\n  /setpagedevice where {\n    pop 3 dict dup begin\n      exch /PageSize exch def\n      /ImagingBBox null def\n      /Policies 1 dict dup begin /PageSize 3 def end def\n    end setpagedevice\n  } {\n    pop\n  } ifelse\n} def\n/pdfStartPage { pdfDictSize dict begin /pdfFill [0] def /pdfStroke [0] def /pdfLastFill false def initmatrix 1 -1 scale 0 -842 translate } def\n/pdfEndPage { end } def\n/q { gsave pdfDictSize dict begin } def\n/Q { end grestore } def\n/re { 4 2 roll m 1 index 0 rlineto 0 exch rlineto neg 0 rlineto h } def\n/m { moveto } def /l { lineto } def /h { closepath } def\n/pdfIm { 6 dict begin /pdfIm exch def 8 [1 0 0 -1 0 1] currentfile /ASCII85Decode filter /FlateDecode filter image end } def\nend\n%%EndResource\n%%EndProlog\n%%BeginSetup\nxpdf begin\n595 842 pdfSetup\n%%EndSetup\n%%Page: 1 1\n%%BeginPageSetup\npdfStartPage\n%%EndPageSetup\nq 0 0 100 100 re f Q\nq 100 0 0 100 50 50 cm 1 1 8 [1 0 0 -1 0 1] currentfile /ASCII85Decode filter /FlateDecode filter image\nGb\"/(!!!!\"!!!!\"!!!!\"!!!!\"!!!!\"!!!!\"!!!!\"!!!!\"~>\nQ\npdfEndPage\nshowpage\n%%Trailer\nend\n%%DocumentSuppliedResources:\n%%EOF\n"
            .to_vec(),
    ));
    // cairo PostScript surface style
    v.push((
        "cairo-ps-style",
        b"%!PS-Adobe-3.0\n%%Creator: cairo 1.16.0 (https://cairographics.org)\n%%CreationDate: Fri Jan  1 00:00:00 2026\n%%Pages: 1\n%%DocumentData: Clean7Bit\n%%LanguageLevel: 2\n%%BoundingBox: 0 0 596 842\n%%EndComments\n%%BeginProlog\nsave\n50 dict begin\n/q { gsave } bind def\n/Q { grestore } bind def\n/cm { 6 array astore concat } bind def\n/w { setlinewidth } bind def\n/d { setdash } bind def\n/m { moveto } bind def\n/l { lineto } bind def\n/c { curveto } bind def\n/h { closepath } bind def\n/f { fill } bind def\n/f* { eofill } bind def\n/Tj { show } bind def\n/ET { } bind def\n/cairo_ascii85_file currentfile /ASCII85Decode filter def\n/cairo_flush_ascii85_file { cairo_ascii85_file status { cairo_ascii85_file flushfile } if } bind def\n/cairo_image { image cairo_flush_ascii85_file } def\n%%EndProlog\n%%Page: 1 1\n%%BeginPageSetup\n%%PageBoundingBox: 0 0 596 842\n%%EndPageSetup\nq 0 0 596 842 rectclip q\n1 0 0 -1 0 842 cm\n0 0 0 setrgbcolor 10 10 m 100 10 l 100 100 l h f\nQ Q\nshowpage\n%%Trailer\nend restore\n%%EOF\n"
            .to_vec(),
    ));
    // the words the scanner looks for, printed as text
    v.push((
        "text-with-the-words",
        b"%!PS\n/Courier findfont 11 scalefont setfont\n72 700 moveto (How to run a script: use exec; a token ring; quit smoking; start the job later.) show\n(%disk is fine in text) pop\nshowpage\n"
            .to_vec(),
    ));
    v.push((
        "plain-text",
        b"Hello\nThis is a text file with @PJL in the middle of a line, not at the start.\n".to_vec(),
    ));
    v.push(("pdf-sample", sample_pdf(3)));
    v.push(("pdf-report", report_pdf()));
    // PJL ahead of a PDF job
    let mut p = b"\x1b%-12345X@PJL SET COPIES=1\r\n@PJL ENTER LANGUAGE=PDF\r\n".to_vec();
    p.extend(sample_pdf(1));
    p.extend_from_slice(b"\x1b%-12345X@PJL EOJ\r\n");
    v.push(("pjl-then-pdf", p));
    v
}

/// Files that are normal in the wild and that the scanner still refuses.
fn by_design() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        (
            "embedded-type1-font-eexec",
            b"%!PS-Adobe-3.0\n%%BeginResource: font Foo\n%!PS-AdobeFont-1.0: Foo 1.0\n11 dict begin /FontName /Foo def currentdict end\ncurrentfile eexec\nd9d66f633b846a989b9974b0179fc6cc445bc2c03103c68570a7b354a4a280ae\n0000000000000000000000000000000000000000000000000000000000000000\ncleartomark\n%%EndResource\n"
                .to_vec(),
        ),
        (
            "ps2write-style-cvx-exec",
            b"%!PS-Adobe-3.0\n%%BeginProlog\ncurrentfile /ASCII85Decode filter /LZWDecode filter cvx exec\n+<VdL~>\n"
                .to_vec(),
        ),
        ("operator-words-in-printed-text", b"%!PS\n/Courier findfont 11 scalefont setfont 72 700 moveto (a2ps listing: x = deletefile(name); cvx(y);) show showpage\n".to_vec()),
        ("statusdict-manualfeed-put", b"%!PS\nstatusdict /manualfeed true put\n(x) show showpage\n".to_vec()),
        ("binary-communications-protocol", b"%!PS\n/s 4 string def currentfile s readstring pop\nABCD\nshowpage\n".to_vec()),
    ]
}

#[test]
fn false_positives_on_the_clean_corpus_are_zero() {
    let mut corpus: Vec<(String, Vec<u8>)> = own_encoders();
    corpus.extend(hand_written().into_iter().map(|(n, d)| (n.to_string(), d)));
    let total = corpus.len();
    let bytes: usize = corpus.iter().map(|(_, d)| d.len()).sum();
    let mut flagged = Vec::new();
    for (name, data) in &corpus {
        let f = scan(data);
        if !f.is_empty() {
            flagged.push(format!("{name}: {:?}", f.iter().take(3).collect::<Vec<_>>()));
        }
    }
    println!("SCANNER CORPUS clean: {total} files, {bytes} bytes, {} flagged", flagged.len());
    assert!(flagged.is_empty(), "false positives:\n{}", flagged.join("\n"));
    assert!(total >= 50, "{total}");
}

#[test]
fn the_refused_by_design_corpus_is_refused() {
    let corpus = by_design();
    let mut n = 0;
    for (name, data) in &corpus {
        let f = scan(data);
        assert!(!f.is_empty(), "{name} was not flagged");
        n += 1;
    }
    println!("SCANNER CORPUS by design: {n} of {} flagged (documented false positives)", corpus.len());
}

#[test]
fn a_big_noisy_raster_is_scanned_quickly_and_clean() {
    // 60 MB of random bytes in a PCL XL page: escape-like and @PJL-like byte
    // patterns turn up by chance, and the scan has to stay linear
    let p = vec![noisy(4000, 5000, PixelFormat::Gray8, 7, true)];
    let mut v = Vec::new();
    axross_printer_raster::pclxl::write_pclxl(&mut v, &job(600), ok(&p)).unwrap();
    let mut pcl = b"\x1bE".to_vec();
    let mut r = Rng(5);
    for _ in 0..60_000 {
        pcl.extend_from_slice(b"\x1b*b1000W");
        pcl.extend((0..1000).map(|_| r.next()));
    }
    let t = std::time::Instant::now();
    assert!(scan(&v).is_empty());
    assert!(scan(&pcl).is_empty(), "{:?}", scan(&pcl));
    let el = t.elapsed();
    println!("SCANNER SPEED: {} MB in {el:?}", (v.len() + pcl.len()) >> 20);
    assert!(el.as_secs() < 20, "{el:?}");
}

/// The scanner on a directory of real files (not stored in the repository):
/// `AXP_REAL_FILES=/some/dir cargo test -p axross-printer-engine --test scan_corpus real_world -- --ignored --nocapture`
#[test]
#[ignore = "needs AXP_REAL_FILES=DIR"]
fn real_world_files_in_a_directory() {
    let Some(dir) = std::env::var_os("AXP_REAL_FILES") else { return };
    let (mut n, mut flagged) = (0, 0);
    let mut names: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
    names.sort();
    for p in names.into_iter().filter(|p| p.is_file()) {
        let data = std::fs::read(&p).unwrap();
        if data.len() < 20 {
            continue;
        }
        let f = scan(&data);
        n += 1;
        if f.is_empty() {
            println!("clean    {} ({} bytes)", p.file_name().unwrap().to_string_lossy(), data.len());
        } else {
            flagged += 1;
            println!(
                "FLAGGED  {} ({} bytes): {} (+{} more)",
                p.file_name().unwrap().to_string_lossy(),
                data.len(),
                f[0].what,
                f.len() - 1
            );
        }
    }
    println!("REAL FILES: {n} files, {flagged} flagged");
}
