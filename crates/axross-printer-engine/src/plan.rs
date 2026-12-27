//! The pipeline planner (docs/DESIGN.md 4.3): from what the printer takes and
//! what the document is, to one decision - which language to send, whether
//! the file goes through untouched, is wrapped in a PDF, or is rendered to
//! pixels and encoded by us - and at which resolution, colour depth and
//! paper size. The planner never guesses a printer's language: a raw, LPD or
//! USB printer has the language its saved profile says, or the job fails
//! with a message that says how to set it.

use crate::ctx::PrinterSpec;
use axross_printer_core::caps::Capabilities;
use axross_printer_core::job::{Color, Duplex, MediaSize};
use axross_printer_core::{Error, JobOptions, Language, Result, Scheme};
use axross_printer_ipp::match_media;
use axross_printer_raster::PixelFormat;
use axross_printer_render::Kind;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// The file goes out as it is.
    Passthrough,
    /// An image or text turned into a one-or-more page PDF.
    WrapPdf,
    /// Rendered by us and encoded.
    Raster,
    /// The user asked for the bytes as they are (`--as-is`): whatever the
    /// format, no conversion of any kind.
    AsIs,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub language: Language,
    pub mode: Mode,
    pub dpi: u32,
    pub format: PixelFormat,
    pub media: MediaSize,
    pub media_pt: (u32, u32),
    /// The printer applies `page-ranges` itself (PDF/JPEG passthrough over IPP).
    pub ranges_by_printer: bool,
    /// Copies are written into the data (raw, LPD, USB), not sent as `copies`.
    pub copies_in_data: bool,
    pub notes: Vec<String>,
    /// Things that were asked for and cannot be done (a warning for the user:
    /// the job goes on without them).
    pub warnings: Vec<String>,
    /// The document format to announce when it is not one of [`Language`]
    /// (as-is mode: `image/png`, `application/octet-stream`).
    pub mime_override: Option<String>,
    /// How it goes out, for the plan line: IPP, raw 9100, LPD or USB.
    pub protocol: &'static str,
}

impl Plan {
    pub fn describe(&self) -> String {
        match self.mode {
            Mode::Passthrough => format!("send the file as {} (unchanged)", self.language),
            Mode::AsIs => format!(
                "send the file as it is: {} over {}, the file's bytes unchanged, nothing converted",
                self.mime_override.as_deref().unwrap_or(self.language.mime()),
                self.protocol
            ),
            Mode::WrapPdf => format!("make a PDF ({}) and send it", self.media.name),
            Mode::Raster => format!(
                "render at {} dpi, {} on {}, encode as {}",
                self.dpi,
                match self.format {
                    PixelFormat::Rgb8 => "colour",
                    PixelFormat::Gray8 => "gray",
                    PixelFormat::Mono1 => "black and white",
                },
                self.media.name,
                self.language
            ),
        }
    }
}

/// The languages a printer takes, in the order we prefer them.
pub fn accepted_languages(spec: &PrinterSpec, caps: Option<&Capabilities>) -> Vec<Language> {
    match spec.uri.scheme {
        Scheme::Ipp | Scheme::Ipps => caps.map(|c| c.languages()).unwrap_or_default(),
        _ => spec.saved.language.into_iter().collect(),
    }
}

fn parse_urf_resolutions(tokens: &[String]) -> Vec<u32> {
    let mut v = Vec::new();
    for t in tokens {
        if let Some(rest) = t.strip_prefix("RS") {
            for n in rest.split(['-', ',']) {
                if let Ok(d) = n.parse::<u32>()
                    && !v.contains(&d)
                {
                    v.push(d);
                }
            }
        }
    }
    v
}

/// The supported value closest to `want` (ties go up).
fn nearest(want: u32, have: &[u32]) -> Option<u32> {
    have.iter().copied().min_by_key(|h| (h.abs_diff(want), u32::MAX - *h))
}

fn wanted_dpi(opts: &JobOptions) -> u32 {
    opts.dpi.unwrap_or(match opts.quality {
        axross_printer_core::Quality::Draft => 150,
        axross_printer_core::Quality::Normal => 300,
        axross_printer_core::Quality::High => 600,
    })
}

fn choose_dpi(spec: &PrinterSpec, caps: Option<&Capabilities>, lang: Language, opts: &JobOptions) -> Result<u32> {
    let want = wanted_dpi(opts);
    let sym = |v: &[(u32, u32)]| v.iter().filter(|(x, y)| x == y).map(|(x, _)| *x).collect::<Vec<u32>>();
    let list: Vec<u32> = match (lang, caps) {
        (Language::Pwg, Some(c)) => sym(&c.pwg_resolutions),
        (Language::Urf, Some(c)) => parse_urf_resolutions(&c.urf),
        (Language::Pclm, Some(c)) => sym(&c.pclm_resolutions),
        _ => Vec::new(),
    };
    if !list.is_empty() {
        return nearest(want, &list).ok_or_else(|| Error::Unsupported("no usable resolution".into()));
    }
    // no list: the user's choice, the profile's, or 300
    let d = opts
        .dpi
        .or(spec.saved.dpi)
        .map(|d| if lang == Language::Pcl { nearest(d, &[75, 100, 150, 200, 300, 600]).unwrap_or(300) } else { d })
        .unwrap_or(match lang {
            Language::Pcl => nearest(want, &[75, 100, 150, 200, 300, 600]).unwrap_or(300),
            Language::Pclxl | Language::PostScript => nearest(want, &[150, 300, 600]).unwrap_or(300),
            _ => 300,
        });
    Ok(d)
}

fn printer_does_color(spec: &PrinterSpec, caps: Option<&Capabilities>) -> bool {
    match caps {
        Some(c) if !c.color_modes.is_empty() => c.color_modes.iter().any(|m| m == "color" || m == "auto"),
        Some(c) if !c.pwg_color_types.is_empty() => {
            c.pwg_color_types.iter().any(|t| t.starts_with("srgb") || t.starts_with("rgb"))
        }
        Some(c) if !c.urf.is_empty() => c.urf.iter().any(|t| t.starts_with("SRGB") || t.starts_with("ADOBERGB")),
        Some(_) => spec.saved.color,
        None => spec.saved.color,
    }
}

fn choose_format(
    lang: Language,
    color: Color,
    color_ok: bool,
    caps: Option<&Capabilities>,
    notes: &mut Vec<String>,
) -> PixelFormat {
    let want_color = match color {
        Color::Color => true,
        Color::Auto => color_ok,
        Color::Gray | Color::Mono => false,
    };
    if want_color && !color_ok {
        notes.push("the printer is black and white: printing in gray".into());
    }
    match lang {
        // PCL 5 raster is bilevel
        Language::Pcl => {
            if want_color || color != Color::Mono {
                notes.push("PCL 5 prints black and white (dithered)".into());
            }
            PixelFormat::Mono1
        }
        Language::Pwg => {
            if want_color && color_ok {
                PixelFormat::Rgb8
            } else if color == Color::Mono && caps.is_some_and(|c| c.pwg_color_types.iter().any(|t| t == "black_1")) {
                PixelFormat::Mono1
            } else {
                PixelFormat::Gray8
            }
        }
        Language::Pclxl | Language::PostScript => {
            if want_color && color_ok {
                PixelFormat::Rgb8
            } else if color == Color::Mono {
                PixelFormat::Mono1
            } else {
                PixelFormat::Gray8
            }
        }
        _ => {
            if want_color && color_ok {
                PixelFormat::Rgb8
            } else {
                PixelFormat::Gray8
            }
        }
    }
}

fn kind_language(k: Kind) -> Option<Language> {
    Some(match k {
        Kind::Pdf => Language::Pdf,
        Kind::Jpeg => Language::Jpeg,
        Kind::PwgRaster => Language::Pwg,
        Kind::Urf => Language::Urf,
        Kind::PclXl => Language::Pclxl,
        Kind::Pcl => Language::Pcl,
        Kind::PostScript => Language::PostScript,
        Kind::Text => Language::Text,
        _ => return None,
    })
}

const RASTER_ORDER: [Language; 6] =
    [Language::Pwg, Language::Urf, Language::Pclm, Language::Pclxl, Language::PostScript, Language::Pcl];

fn no_language_error(spec: &PrinterSpec) -> Error {
    Error::Unsupported(format!(
        "{} has no page language set. Raw, LPD and USB printers need one (the tool never guesses): `axross-printer info -P {}` shows what the printer says it speaks; then `axross-printer add {} {} --language pclxl|pcl|ps|pdf|pwg|urf`.",
        spec.name, spec.name, spec.name, spec.uri
    ))
}

fn protocol_name(spec: &PrinterSpec) -> &'static str {
    match spec.uri.scheme {
        Scheme::Ipp => "IPP",
        Scheme::Ipps => "IPPS",
        Scheme::Socket => "raw 9100",
        Scheme::Lpd => "LPD",
        Scheme::Usb => "USB",
    }
}

/// The document format a file is announced as in as-is mode.
pub fn as_is_mime(kind: Kind) -> &'static str {
    match kind {
        Kind::Pdf => "application/pdf",
        Kind::Jpeg => "image/jpeg",
        Kind::Png => "image/png",
        Kind::PwgRaster => "image/pwg-raster",
        Kind::Urf => "image/urf",
        Kind::PclXl => "application/vnd.hp-PCLXL",
        Kind::Pcl => "application/vnd.hp-PCL",
        Kind::PostScript => "application/postscript",
        Kind::Text => "text/plain",
        Kind::Unknown => "application/octet-stream",
    }
}

/// The setting "send files as they are when possible", for this printer: its
/// own choice wins over the general setting.
pub fn as_is_preferred(settings: &axross_printer_core::Settings, saved: &axross_printer_core::SavedPrinter) -> bool {
    saved.as_is.unwrap_or(settings.as_is)
}

/// Does the printer take this file's format as it is (so "when possible" applies)?
fn takes_as_is(spec: &PrinterSpec, caps: Option<&Capabilities>, kind: Kind) -> bool {
    if kind == Kind::Unknown {
        return false;
    }
    if spec.is_ipp() {
        let mime = as_is_mime(kind);
        return caps.is_some_and(|c| c.formats.iter().any(|f| f.eq_ignore_ascii_case(mime)));
    }
    kind_language(kind).is_some_and(|l| spec.saved.language == Some(l))
}

/// The as-is plan: the bytes go out unchanged, whatever the planner would
/// have done. What cannot be honoured without rendering is a warning.
fn plan_as_is(spec: &PrinterSpec, caps: Option<&Capabilities>, kind: Kind, opts: &JobOptions) -> Result<Plan> {
    let ipp = spec.is_ipp();
    let media = match &opts.media {
        Some(m) => MediaSize::resolve(m)?,
        None => MediaSize::resolve("a4").expect("a4"),
    };
    let media_pt = ((media.w as f64 * 72.0 / 2540.0).round() as u32, (media.h as f64 * 72.0 / 2540.0).round() as u32);
    let mime = as_is_mime(kind);
    let mut warnings = Vec::new();
    let mut ranges_by_printer = false;
    if ipp {
        if let Some(c) = caps
            && !c.formats.is_empty()
            && !c.formats.iter().any(|f| f.eq_ignore_ascii_case(mime))
        {
            warnings.push(format!(
                "the printer does not list {mime} as a document format it takes: sent anyway, it may refuse or print garbage"
            ));
        }
        if !opts.ranges.is_all() {
            if caps.is_none_or(|c| c.page_ranges) {
                ranges_by_printer = true;
                if !matches!(kind, Kind::Pdf | Kind::Jpeg) {
                    warnings.push(format!("page ranges are left to the printer for {mime}: it may ignore them"));
                }
            } else {
                warnings.push(
                    "page ranges ignored: the printer does not apply them and the file is not rendered here".into(),
                );
            }
        }
    } else {
        if !opts.ranges.is_all() {
            warnings.push("page ranges ignored: they need rendering and the file is sent as it is".into());
        }
        if opts.pjl_wrap {
            // copies, duplex and paper go into the PJL envelope
            if opts.color != Color::Auto {
                warnings.push("colour mode ignored: it cannot be set for a file sent as it is".into());
            }
            if opts.quality != axross_printer_core::Quality::Normal {
                warnings.push("quality ignored: it cannot be set for a file sent as it is".into());
            }
            if opts.media.as_deref().is_some_and(|m| axross_printer_raw::pjl::paper_name(m).is_none()) {
                warnings.push("paper size ignored: PJL has no name for it".into());
            }
        } else {
            if opts.copies > 1 {
                warnings.push("copies cannot be set for a file sent as it is without --pjl-wrap: sent once".into());
            }
            if opts.duplex != Duplex::Off {
                warnings.push("two-sided printing cannot be set for a file sent as it is without --pjl-wrap".into());
            }
            if opts.media.is_some() {
                warnings.push("paper size cannot be set for a file sent as it is without --pjl-wrap".into());
            }
            if opts.color != Color::Auto || opts.quality != axross_printer_core::Quality::Normal {
                warnings.push("colour mode and quality cannot be set for a file sent as it is".into());
            }
        }
        if opts.orientation != axross_printer_core::Orientation::Auto {
            warnings.push("orientation ignored: it needs rendering and the file is sent as it is".into());
        }
    }
    if opts.scaling != axross_printer_core::Scaling::Fit {
        warnings.push("scaling ignored: it needs rendering and the file is sent as it is".into());
    }
    if opts.dpi.is_some() || opts.format.is_some() {
        warnings.push("--dpi and --format ignored: nothing is rendered or converted".into());
    }
    Ok(Plan {
        language: kind_language(kind).unwrap_or(Language::Pdf),
        mode: Mode::AsIs,
        dpi: 0,
        format: PixelFormat::Rgb8,
        media,
        media_pt,
        ranges_by_printer,
        copies_in_data: false,
        notes: if opts.pjl_wrap && !spec.is_ipp() {
            vec!["a PJL envelope (UEL, JOB, EOJ) goes around the file; the file's own bytes are unchanged".into()]
        } else {
            Vec::new()
        },
        warnings,
        mime_override: Some(mime.to_string()),
        protocol: protocol_name(spec),
    })
}

/// Decide how to print a document of `kind` with `pages` pages.
pub fn plan_job(spec: &PrinterSpec, caps: Option<&Capabilities>, kind: Kind, opts: &JobOptions) -> Result<Plan> {
    opts.validate()?;
    if opts.as_is || (opts.as_is_when_possible && opts.format.is_none() && takes_as_is(spec, caps, kind)) {
        return plan_as_is(spec, caps, kind, opts);
    }
    let ipp = spec.is_ipp();
    let mut accepted = accepted_languages(spec, caps);
    if let Some(f) = opts.format {
        // an explicit --format is the user's word (and the only way to override a profile)
        accepted = vec![f];
    }
    if accepted.is_empty() {
        return Err(if ipp {
            Error::Unsupported(
                "the printer lists no document format we can produce (PDF, PWG Raster, URF, PCLm, PCL XL, PostScript)"
                    .into(),
            )
        } else {
            no_language_error(spec)
        });
    }
    let mut notes = Vec::new();

    // paper
    let media = match &opts.media {
        Some(m) => MediaSize::resolve(m)?,
        None => caps
            .and_then(|c| MediaSize::from_pwg(&c.media_default))
            .or_else(|| spec.saved.paper.as_deref().and_then(|p| MediaSize::resolve(p).ok()))
            .unwrap_or_else(|| MediaSize::resolve("a4").expect("a4")),
    };
    let media = match caps {
        Some(c) if ipp => match_media(c, &media).and_then(|n| MediaSize::from_pwg(&n)).unwrap_or(media),
        _ => media,
    };
    let media_pt = ((media.w as f64 * 72.0 / 2540.0).round() as u32, (media.h as f64 * 72.0 / 2540.0).round() as u32);

    // duplex
    if opts.duplex != Duplex::Off {
        match caps {
            Some(c) if ipp && !c.sides.is_empty() && !c.sides.iter().any(|s| s == opts.duplex.ipp()) => {
                return Err(Error::Unsupported(format!(
                    "the printer does not offer {} (it lists: {})",
                    opts.duplex.ipp(),
                    c.sides.join(", ")
                )));
            }
            _ if !ipp && !spec.saved.duplex => {
                return Err(Error::Unsupported(format!(
                    "{} is not set up for duplex (add it with --duplex)",
                    spec.name
                )));
            }
            _ => {}
        }
    }

    let base = |language, mode, dpi, format| Plan {
        language,
        mode,
        dpi,
        format,
        media: media.clone(),
        media_pt,
        ranges_by_printer: false,
        copies_in_data: !ipp,
        notes: Vec::new(),
        warnings: Vec::new(),
        mime_override: None,
        protocol: protocol_name(spec),
    };

    // 1. ready-made printer data: only to a printer that speaks it
    if kind.is_printer_language() {
        let lang = kind_language(kind).expect("a language");
        if !accepted.contains(&lang) {
            return Err(Error::Unsupported(format!(
                "this file is {} but {} takes {}",
                kind.name(),
                spec.name,
                accepted.iter().map(|l| l.name()).collect::<Vec<_>>().join(", ")
            )));
        }
        let mut p = base(lang, Mode::Passthrough, 0, PixelFormat::Rgb8);
        p.copies_in_data = false;
        if !ipp && opts.copies > 1 {
            p.notes.push("copies of ready-made data are not added: the file decides".into());
        }
        return Ok(p);
    }

    let needs_render_for_ranges = !opts.ranges.is_all();
    let color_ok = printer_does_color(spec, caps);

    // 2. PDF straight through
    if kind == Kind::Pdf && accepted.contains(&Language::Pdf) && (ipp || !needs_render_for_ranges) {
        let mut p = base(Language::Pdf, Mode::Passthrough, 0, PixelFormat::Rgb8);
        p.ranges_by_printer = ipp && needs_render_for_ranges;
        if ipp && needs_render_for_ranges && caps.is_some_and(|c| !c.page_ranges) {
            // the printer does not apply page ranges: render instead (below)
        } else {
            p.copies_in_data = false;
            if !ipp && opts.copies > 1 {
                p.notes.push("PDF is sent once: send the job again for more copies".into());
            }
            return Ok(p);
        }
    }

    // 3. images and text into a PDF
    if matches!(kind, Kind::Jpeg | Kind::Png | Kind::Text)
        && accepted.contains(&Language::Pdf)
        && opts.format.is_none()
        && !needs_render_for_ranges
    {
        let mut p = base(Language::Pdf, Mode::WrapPdf, 0, PixelFormat::Rgb8);
        p.copies_in_data = false;
        return Ok(p);
    }
    // 3b. a JPEG straight to a printer that takes image/jpeg
    if kind == Kind::Jpeg && accepted.contains(&Language::Jpeg) && opts.format.is_none() && ipp {
        let mut p = base(Language::Jpeg, Mode::Passthrough, 0, PixelFormat::Rgb8);
        p.copies_in_data = false;
        return Ok(p);
    }
    if kind == Kind::Text && accepted.contains(&Language::Text) && opts.format.is_none() && ipp && opts.ranges.is_all()
    {
        let mut p = base(Language::Text, Mode::Passthrough, 0, PixelFormat::Rgb8);
        p.copies_in_data = false;
        return Ok(p);
    }

    // 4. render and encode
    let lang = RASTER_ORDER.iter().copied().find(|l| accepted.contains(l));
    let Some(lang) = lang else {
        return Err(Error::Unsupported(format!(
            "{} takes {} but none of that can be produced from a {} document here",
            spec.name,
            accepted.iter().map(|l| l.name()).collect::<Vec<_>>().join(", "),
            kind.name()
        )));
    };
    if lang == Language::Pclm && matches!(opts.color, Color::Mono) {
        notes.push("PCLm has no 1-bit mode: gray".into());
    }
    let dpi = choose_dpi(spec, caps, lang, opts)?;
    let format = choose_format(lang, opts.color, color_ok, caps, &mut notes);
    let mut p = base(lang, Mode::Raster, dpi, format);
    p.notes = notes;
    Ok(p)
}

#[cfg(test)]
#[allow(clippy::field_reassign_with_default)]
mod tests {
    use super::*;
    use axross_printer_core::PrinterUri;
    use axross_printer_core::store::SavedPrinter;

    fn spec(uri: &str, lang: Option<Language>) -> PrinterSpec {
        let saved = SavedPrinter {
            name: "p".into(),
            uri: uri.into(),
            language: lang,
            allow_plain_ipp: true,
            color: true,
            ..Default::default()
        };
        PrinterSpec { name: "p".into(), uri: PrinterUri::parse(uri).unwrap(), saved }
    }

    fn caps(formats: &[&str]) -> Capabilities {
        Capabilities {
            formats: formats.iter().map(|s| s.to_string()).collect(),
            pwg_resolutions: vec![(300, 300), (600, 600)],
            urf: vec!["W8".into(), "SRGB24".into(), "RS300-600".into()],
            color_modes: vec!["color".into(), "monochrome".into()],
            sides: vec!["one-sided".into(), "two-sided-long-edge".into()],
            media: vec!["iso_a4_210x297mm".into(), "na_letter_8.5x11in".into()],
            media_default: "iso_a4_210x297mm".into(),
            page_ranges: true,
            ..Default::default()
        }
    }

    #[test]
    fn pdf_goes_through_when_the_printer_takes_pdf() {
        let c = caps(&["application/pdf", "image/pwg-raster"]);
        let p = plan_job(&spec("ipps://h/ipp/print", None), Some(&c), Kind::Pdf, &JobOptions::default()).unwrap();
        assert_eq!((p.mode, p.language), (Mode::Passthrough, Language::Pdf));
        // page ranges are sent to the printer
        let mut o = JobOptions::default();
        o.ranges = axross_printer_core::PageRanges::parse("2-3").unwrap();
        let p = plan_job(&spec("ipps://h/ipp/print", None), Some(&c), Kind::Pdf, &o).unwrap();
        assert!(p.ranges_by_printer);
        // a printer that does not apply ranges gets rendered pages
        let mut c2 = c.clone();
        c2.page_ranges = false;
        let p = plan_job(&spec("ipps://h/ipp/print", None), Some(&c2), Kind::Pdf, &o).unwrap();
        assert_eq!((p.mode, p.language), (Mode::Raster, Language::Pwg));
    }

    #[test]
    fn raster_order_and_resolution() {
        let c = caps(&["image/urf", "image/pwg-raster"]);
        let p = plan_job(&spec("ipps://h/ipp/print", None), Some(&c), Kind::Pdf, &JobOptions::default()).unwrap();
        assert_eq!((p.mode, p.language, p.dpi, p.format), (Mode::Raster, Language::Pwg, 300, PixelFormat::Rgb8));
        let mut o = JobOptions::default();
        o.quality = axross_printer_core::Quality::High;
        assert_eq!(plan_job(&spec("ipps://h/ipp/print", None), Some(&c), Kind::Pdf, &o).unwrap().dpi, 600);
        // URF only
        let u = caps(&["image/urf"]);
        let p = plan_job(&spec("ipps://h/ipp/print", None), Some(&u), Kind::Png, &JobOptions::default()).unwrap();
        assert_eq!((p.language, p.dpi), (Language::Urf, 300));
        // gray requested
        let mut o = JobOptions::default();
        o.color = Color::Gray;
        assert_eq!(
            plan_job(&spec("ipps://h/ipp/print", None), Some(&c), Kind::Pdf, &o).unwrap().format,
            PixelFormat::Gray8
        );
    }

    #[test]
    fn images_and_text_become_pdf_when_possible() {
        let c = caps(&["application/pdf"]);
        for k in [Kind::Png, Kind::Jpeg, Kind::Text] {
            let p = plan_job(&spec("ipps://h/ipp/print", None), Some(&c), k, &JobOptions::default()).unwrap();
            assert_eq!(p.mode, Mode::WrapPdf, "{k:?}");
        }
        let j = caps(&["image/jpeg", "image/urf"]);
        let p = plan_job(&spec("ipps://h/ipp/print", None), Some(&j), Kind::Jpeg, &JobOptions::default()).unwrap();
        assert_eq!((p.mode, p.language), (Mode::Passthrough, Language::Jpeg));
        let p = plan_job(&spec("ipps://h/ipp/print", None), Some(&j), Kind::Png, &JobOptions::default()).unwrap();
        assert_eq!((p.mode, p.language), (Mode::Raster, Language::Urf));
    }

    #[test]
    fn raw_printers_never_guess() {
        let s = spec("socket://10.0.0.5", None);
        let e = plan_job(&s, None, Kind::Pdf, &JobOptions::default()).unwrap_err();
        assert!(matches!(e, Error::Unsupported(ref m) if m.contains("--language")), "{e:?}");
        let s = spec("socket://10.0.0.5", Some(Language::Pclxl));
        let p = plan_job(&s, None, Kind::Pdf, &JobOptions::default()).unwrap();
        assert_eq!((p.mode, p.language, p.dpi), (Mode::Raster, Language::Pclxl, 300));
        assert!(p.copies_in_data);
        // ready-made data of the wrong language is refused
        let e = plan_job(&s, None, Kind::PostScript, &JobOptions::default()).unwrap_err();
        assert!(matches!(e, Error::Unsupported(_)));
        // and of the right one passes
        assert_eq!(
            plan_job(
                &spec("socket://10.0.0.5", Some(Language::PostScript)),
                None,
                Kind::PostScript,
                &JobOptions::default()
            )
            .unwrap()
            .mode,
            Mode::Passthrough
        );
        // an explicit --format is the user's word
        let mut o = JobOptions::default();
        o.format = Some(Language::Pcl);
        assert_eq!(plan_job(&s, None, Kind::Pdf, &o).unwrap().language, Language::Pcl);
    }

    #[test]
    fn pcl5_is_mono_and_pdf_to_raw_pdf_printer() {
        let s = spec("socket://h", Some(Language::Pcl));
        let p = plan_job(&s, None, Kind::Pdf, &JobOptions::default()).unwrap();
        assert_eq!(p.format, PixelFormat::Mono1);
        assert!(!p.notes.is_empty());
        let s = spec("lpd://h/raw", Some(Language::Pdf));
        let p = plan_job(&s, None, Kind::Pdf, &JobOptions::default()).unwrap();
        assert_eq!(p.mode, Mode::Passthrough);
        // a raw PDF printer cannot apply ranges and has no raster language
        let mut o = JobOptions::default();
        o.ranges = axross_printer_core::PageRanges::parse("1").unwrap();
        assert!(plan_job(&s, None, Kind::Pdf, &o).is_err());
    }

    #[test]
    fn duplex_checks() {
        let c = caps(&["application/pdf"]);
        let mut o = JobOptions::default();
        o.duplex = Duplex::Short;
        assert!(matches!(
            plan_job(&spec("ipps://h/ipp/print", None), Some(&c), Kind::Pdf, &o),
            Err(Error::Unsupported(_))
        ));
        o.duplex = Duplex::Long;
        assert!(plan_job(&spec("ipps://h/ipp/print", None), Some(&c), Kind::Pdf, &o).is_ok());
        assert!(plan_job(&spec("socket://h", Some(Language::Pclxl)), None, Kind::Pdf, &o).is_err());
    }

    #[test]
    fn paper_defaults_to_the_printers() {
        let c = caps(&["application/pdf", "image/pwg-raster"]);
        let mut o = JobOptions::default();
        o.media = Some("letter".into());
        o.copies = 2;
        let p = plan_job(&spec("ipps://h/ipp/print", None), Some(&c), Kind::Png, &o).unwrap();
        assert_eq!(p.media.name, "na_letter_8.5x11in");
        assert_eq!(p.media_pt, (612, 792));
        let p = plan_job(&spec("ipps://h/ipp/print", None), Some(&c), Kind::Png, &JobOptions::default()).unwrap();
        assert_eq!(p.media.name, "iso_a4_210x297mm");
    }

    #[test]
    fn nearest_resolution() {
        assert_eq!(nearest(300, &[600, 300]), Some(300));
        assert_eq!(nearest(450, &[300, 600]), Some(600));
        assert_eq!(nearest(100, &[300, 600]), Some(300));
        assert_eq!(parse_urf_resolutions(&["V1.4".into(), "RS300-600".into(), "RS150".into()]), vec![300, 600, 150]);
    }
}
