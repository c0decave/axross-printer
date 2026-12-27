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

use axross_printer_engine::scan::{Class, scan};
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

/// The cipher of Adobe Type 1 fonts (eexec), to build real embedded fonts.
fn eexec_encrypt(plain: &[u8], hex: bool) -> Vec<u8> {
    let mut r: u16 = 55665;
    let mut cipher = Vec::new();
    for &p in [0x11u8, 0x22, 0x33, 0x44].iter().chain(plain) {
        let c = p ^ (r >> 8) as u8;
        r = (c as u16).wrapping_add(r).wrapping_mul(52845).wrapping_add(22719);
        cipher.push(c);
    }
    if !hex {
        return cipher;
    }
    let mut v = Vec::new();
    for (i, c) in cipher.iter().enumerate() {
        v.extend_from_slice(format!("{c:02x}").as_bytes());
        if i % 32 == 31 {
            v.push(b'\n');
        }
    }
    v
}

/// A DSC document with one Type 1 font resource whose private part is `plain`.
fn font_document(plain: &[u8], hex: bool) -> Vec<u8> {
    let mut d = b"%!PS-Adobe-3.0\n%%DocumentNeededResources: font Foo\n%%EndComments\n%%BeginProlog\n%%BeginResource: font Foo\n%!PS-AdobeFont-1.0: Foo 1.0\n11 dict begin /FontName /Foo def /FontType 1 def currentdict end\ncurrentfile eexec\n".to_vec();
    d.extend(eexec_encrypt(plain, hex));
    d.push(b'\n');
    for _ in 0..8 {
        d.extend_from_slice(&[b'0'; 64]);
        d.push(b'\n');
    }
    d.extend_from_slice(b"cleartomark\n%%EndResource\n%%EndProlog\n%%Page: 1 1\n/Foo findfont 12 scalefont setfont 72 700 moveto (hi) show showpage\n%%EOF\n");
    d
}

const TYPE1_PRIVATE: &[u8] = b"dup /Private 8 dict dup begin /RD {string currentfile exch readstring pop} executeonly def /ND {noaccess def} executeonly def /BlueValues [-15 0 700 715] def /OtherSubrs [ {} {} {} {systemdict /internaldict known not {pop 3} {1183615869 systemdict /internaldict get exec dup /startlock known {/startlock get exec} {dup /strtlck known {/strtlck get exec} {pop 3} ifelse} ifelse} ifelse} executeonly] def /Subrs 1 array dup 0 5 RD 12345 NP ND end readonly put noaccess put dup /FontName get exch definefont pop mark currentfile closefile";

/// Documents that real drivers write, rebuilt from the published formats and
/// from what the idioms are known to look like (no driver output was
/// available: see docs/SCANNER.md). The scanner must let all of them pass.
fn driver_idioms() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        (
            "type1-font-eexec-binary",
            font_document(TYPE1_PRIVATE, false),
        ),
        ("type1-font-eexec-hex", font_document(TYPE1_PRIVATE, true)),
        (
            "mspscript5-prolog",
            b"%!PS-Adobe-3.0\n%%Title: Doc\n%%Creator: PScript5.dll Version 5.2.2\n%%LanguageLevel: 3\n%%EndComments\n%%BeginProlog\n%%BeginResource: file Pscript_WinNT_ErrorHandler 5.0 0\n/currentpacking where{pop/oldpack currentpacking def/setpacking where{pop false setpacking}if}if\nuserdict /Pscript_Win_Driver_Incr 200 dict dup begin put\n/FatalErrorIf{{initgraphics findfont exch scalefont setfont counttomark 3 div cvi{moveto show}repeat showpage quit}{cleartomark}ifelse}bind def\n/VM? {vmstatus exch sub exch pop gt { [(This job requires more memory than is available in this printer.) 100 500] 12 /Times-Roman FatalErrorIf}if} bind def\n/ps_ver /languagelevel where {pop languagelevel} {1} ifelse def\n/Pscript_Win_Utils_L2 {/Pscript_Win_Utils_L2 where{pop}{ /ct_Pad where { }{}ifelse }ifelse} def\n[/Pscript_Win_Compat /Pscript_Win_Driver_L2] {/ProcSet findresource pop} forall\n%%EndResource\n%%EndProlog\n%%BeginSetup\nmark {\n%%BeginFeature: *PageSize A4\n<</PageSize [595 842] /ImagingBBox null>> setpagedevice\n%%EndFeature\n} stopped cleartomark\n%%EndSetup\n%%Page: 1 1\n/Helvetica findfont 12 scalefont setfont 72 700 moveto (hi) show showpage\n%%EOF\n"
                .to_vec(),
        ),
        (
            "adobe-level-check-idioms",
            b"%!PS-Adobe-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n%%BeginProlog\n/gt38? mark {version cvx exec} stopped {cleartomark true} {38 gt exch pop} ifelse def\n/L2? /languagelevel where {pop languagelevel 2 ge} {false} ifelse def\nuserdict /annotatepage 2 copy known {get exec} {pop pop} ifelse\nsystemdict /languagelevel 2 copy known {get exec} {pop pop 1} ifelse pop\n/Adobe_x 20 dict def Adobe_x begin /initialize {} def end\nAdobe_x /initialize get exec\n/bd {bind def} bind def\n/currentdistillerparams where {pop currentdistillerparams /CoreDistVersion get 5000 lt} {true} ifelse {} if\n%%EndProlog\n%%Page: 1 1\n0 0 moveto 100 100 lineto stroke showpage\n%%EOF\n"
                .to_vec(),
        ),
        (
            "adobe-illustrator-reads-its-own-stream",
            b"%!PS-Adobe-3.0 EPSF-3.0\n%%Creator: Adobe Illustrator(R) 8.0\n%%EndComments\n%%BeginProlog\n/buffer 256 string def\n/readline_ai { currentfile buffer readline pop pop } def\n/readblock { currentfile 100 string readstring pop pop } def\n%%EndProlog\nreadline_ai\n%AI5_Begin\nshowpage\n%%EOF\n"
                .to_vec(),
        ),
        (
            "ghostscript-ps2write-style",
            b"%!PS-Adobe-3.0\n%%Creator: GPL Ghostscript\n%%LanguageLevel: 2\n%%EndComments\n%%BeginProlog\n/pdfmark where {pop} {userdict /pdfmark /cleartomark load put} ifelse\nsystemdict /setdistillerparams known {} if\n/FontSetInit /ProcSet findresource begin\n/GS_Dict 40 dict def GS_Dict begin /showpage_hook {} def end\n[/Foo] cvx bind pop\n/img { currentfile /ASCII85Decode filter /RunLengthDecode filter } bind def\n%%EndProlog\n%%Page: 1 1\n1 1 8 [1 0 0 -1 0 1] currentfile /ASCII85Decode filter image\n!!~>\nshowpage\n%%EOF\n"
                .to_vec(),
        ),
        (
            "level1-statusdict-driver",
            b"%!PS-Adobe-2.0\n%%EndComments\nstatusdict /manualfeed true put\nstatusdict begin 1 setduplexmode end\n/legal where {pop} {userdict /legal {} put} ifelse\n(x) show showpage\n"
                .to_vec(),
        ),
    ]
}

/// Constructs the scanner must flag as dynamic code (the printer would run
/// something it cannot see), each with a reason.
fn dynamic_code() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        // the review's bypass probes (round 2, F1)
        (
            "ps1-dictstack-patched-procedure",
            b"%!PS\n/hit null def\ncountdictstack array dictstack 0 get\n{ exch dup 100 string cvs length 15 eq { /hit exch def } { pop } ifelse pop } forall\n/p { 0 } def\np 0 hit put\n<< /X 0 >> p\n".to_vec(),
        ),
        (
            "ps2-dictstack-stopped",
            b"%!PS\n/hit null def\ncountdictstack array dictstack 0 get { exch pop dup 100 string cvs length 15 eq { /hit exch def } { pop } ifelse } forall\n<< /X 0 >> hit stopped pop\n".to_vec(),
        ),
        (
            "ps3-systemdict-forall",
            b"%!PS\nsystemdict { pop dup type /operatortype eq { pop } { pop } ifelse } forall\n".to_vec(),
        ),
        ("patched-procedure-without-dictstack", b"%!PS\n/p { 0 } def\n/q { 1 } def\np 0 q put\np\n".to_vec()),
        ("stopped-on-a-computed-object", b"%!PS\n/f 1 def f stopped pop\n".to_vec()),
        ("computed-key-from-systemdict", b"%!PS\n/k (abc) def systemdict k get exec\n".to_vec()),
        ("name-built-from-a-string-then-load", b"%!PS\n(abc) cvn load pop\n".to_vec()),
        ("cvx-exec-of-a-computed-string", b"%!PS-Adobe-3.0\n(1 2 add) cvx exec\n".to_vec()),
        ("cvx-exec-without-dsc-idiom", b"%!PS\nversion cvx exec\n".to_vec()),
        ("token-from-a-string", b"%!PS\n(1 2 add) token pop pop\n".to_vec()),
        ("quit-at-the-top-level", b"%!PS-Adobe-3.0\nquit\n".to_vec()),
        ("eexec-outside-a-font-resource", b"%!PS-Adobe-3.0\ncurrentfile eexec\nabcd\n".to_vec()),
        ("systemdict-begin-redefines-operators", b"%!PS\nsystemdict begin /add { sub } def end\n".to_vec()),
        ("statusdict-unknown-key", b"%!PS\nstatusdict /foo 1 put\n".to_vec()),
        // binary tokens (round 2, F3)
        ("binary-token-system-name", b"%!PS\n<< /X 0 >> \x92@\n".to_vec()),
        ("binary-token-object-sequence", b"%!PS\n\x80\x03\x00\x08\x00\x00\x00\x00\n".to_vec()),
        // PostScript passthrough in a PDF (round 2, F4)
        (
            "pdf-ps-xobject",
            b"%PDF-1.4\n1 0 obj<</Type/XObject/Subtype/PS/Length 8>>stream\nshowpage\nendstream endobj\n%%EOF\n".to_vec(),
        ),
        ("pdf-ps-xobject-no-space", b"%PDF-1.4\n1 0 obj<</Subtype/PS>>endobj\n".to_vec()),
        ("ps-program-in-a-pdf", b"%PDF-1.4\n1 0 obj<<>>\nstream\n%!PS\n1 2 add\nendstream endobj\n".to_vec()),
        // a page language that the scanner does not know (round 2, F2)
        (
            "unknown-language",
            b"\x1b%-12345X@PJL ENTER LANGUAGE=FOOLANG9\r\n1 2 add pop\n\x1b%-12345X".to_vec(),
        ),
    ]
}

/// Named device operations: refused whatever else is allowed.
fn named_device_operations() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("setsystemparams", b"%!PS-Adobe-3.0\n<< /Password 0 >> setsystemparams\n".to_vec()),
        ("startjob", b"%!PS-Adobe-3.0\n0 startjob pop\n".to_vec()),
        ("disk-write", b"%!PS-Adobe-3.0\n(%disk0%x) (w) file closefile\n".to_vec()),
        ("deletefile", b"%!PS-Adobe-3.0\n(x) deletefile\n".to_vec()),
        ("first-ENTER-is-postscript", b"\x1b%-12345X@PJL ENTER LANGUAGE=POSTSCRIPT\r\n@PJL ENTER LANGUAGE=PCL\r\n<< /Password 0 >> setsystemparams\r\n\x1b%-12345X".to_vec()),
        ("kyocera-kpdl3", b"\x1b%-12345X@PJL ENTER LANGUAGE=KPDL3\r\n<< /Password 0 >> setsystemparams\r\n\x1b%-12345X".to_vec()),
        ("brother-br-script3", b"\x1b%-12345X@PJL ENTER LANGUAGE=BR-SCRIPT3\r\n(%disk0%x) (w) file closefile\r\n\x1b%-12345X".to_vec()),
        (
            "named-operator-inside-an-embedded-font",
            font_document(b"dup /Private 8 dict dup begin (x) deletefile end", false),
        ),
        ("pjl-fsdownload", b"@PJL FSDOWNLOAD FORMAT:BINARY SIZE=1 NAME=\"0:/x\"\r\n".to_vec()),
        ("pjl-after-a-form-feed", b"\x0c@PJL FSDOWNLOAD NAME=\"0:/x\"\r\n".to_vec()),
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
fn driver_idioms_pass_as_benign() {
    let corpus = driver_idioms();
    let mut bad = Vec::new();
    for (name, data) in &corpus {
        let f = scan(data);
        if !f.is_empty() {
            bad.push(format!("{name}: {:?}", f.iter().take(3).collect::<Vec<_>>()));
        }
    }
    println!("SCANNER CORPUS drivers: {} files, {} flagged", corpus.len(), bad.len());
    assert!(bad.is_empty(), "false positives on driver idioms:\n{}", bad.join("\n"));
}

#[test]
fn dynamic_code_is_classified_as_dynamic_not_hard() {
    for (name, data) in dynamic_code() {
        let f = scan(&data);
        assert!(!f.is_empty(), "{name} was not flagged");
        assert!(f.iter().all(|x| x.class == Class::Dynamic), "{name}: {f:?}");
    }
}

#[test]
fn named_device_operations_are_always_hard() {
    for (name, data) in named_device_operations() {
        let f = scan(&data);
        assert!(f.iter().any(|x| x.class == Class::Hard), "{name}: {f:?}");
    }
}

/// Every PostScript and EPS file under the usual system directories (the
/// review found 35 here: Tk's logos, vim's print prologs). All must pass;
/// the test says so when a machine has none.
#[test]
fn real_postscript_files_on_this_machine_pass() {
    fn walk(dir: &std::path::Path, depth: usize, out: &mut Vec<std::path::PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() && depth < 6 {
                walk(&p, depth + 1, out);
            } else if t.is_file()
                && p.extension().and_then(|x| x.to_str()).is_some_and(|x| matches!(x, "ps" | "eps" | "epsf"))
            {
                out.push(p);
            }
        }
    }
    let mut files = Vec::new();
    for d in ["/usr/share", "/usr/lib", "/opt"] {
        walk(std::path::Path::new(d), 0, &mut files);
    }
    files.sort();
    let (mut n, mut flagged) = (0, Vec::new());
    for p in &files {
        let Ok(data) = std::fs::read(p) else { continue };
        if !(data.starts_with(b"%!") && data.len() < 20 << 20) {
            continue;
        }
        n += 1;
        let f = scan(&data);
        if !f.is_empty() {
            flagged.push(format!("{}: {} at {}", p.display(), f[0].what, f[0].offset));
        }
    }
    println!("SCANNER CORPUS real files on this machine: {n} files, {} flagged", flagged.len());
    assert!(flagged.is_empty(), "refused real files:\n{}", flagged.join("\n"));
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
