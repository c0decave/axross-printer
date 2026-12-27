//! Printing: prepare the data (scan, plan, render, encode), then send it
//! over the printer's transport. Rendering is streamed one page at a time
//! (one parse of the document, one deadline for the whole job, a cap on the
//! page count and on the encoded output), and the input is held once: the
//! document, the payload and the sender share one `Arc`.

use crate::ScanPolicy;
use crate::ctx::{Ctx, PrinterSpec};
use crate::history;
use crate::plan::{Mode, Plan, plan_job};
use crate::scan;
use axross_printer_core::caps::{Capabilities, JobState};
use axross_printer_core::{Deadline, Error, JobOptions, Language, Result, Scheme};
use axross_printer_ipp::job_attributes;
use axross_printer_raster::pwg::SheetBack;
use axross_printer_raster::{JobSpec, Page, PixelFormat, convert};
use axross_printer_raw::pjl::PjlJob;
use axross_printer_render::{Budget, Document, Kind, RenderTarget, open_bytes, page_stream, render_pages, sniff, wrap};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Debug)]
pub enum Event {
    Info(String),
    /// The scanner found something in a file that is sent as it is (a
    /// warning; the file is sent).
    ScanWarning(ScanWarning),
    /// How the file goes out: as it is (nothing converted) or converted here.
    Mode {
        as_is: bool,
    },
    Rendering {
        done: u32,
        total: u32,
    },
    Sending {
        sent: u64,
        total: u64,
    },
    Sent {
        job_id: Option<u32>,
    },
    State(JobState),
}

/// What the scanner found in a ready-made file, as a warning.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScanWarning {
    /// Named printer-control operations (otherwise: code that cannot be checked).
    pub control: bool,
    /// The first findings, each with its byte offset.
    pub reasons: Vec<String>,
    pub more: usize,
}

impl ScanWarning {
    /// One line for a terminal or a log.
    pub fn line(&self) -> String {
        let what = if self.control {
            "this file contains commands that control the printer itself"
        } else {
            "the printer will run PostScript from this file that cannot be checked in advance"
        };
        let more = if self.more > 0 { format!("; and {} more", self.more) } else { String::new() };
        format!("{what} ({}{more})", self.reasons.join("; "))
    }
}

#[derive(Clone, Debug)]
pub struct JobResult {
    pub job_id: Option<u32>,
    /// Bytes put on the wire (with `--pjl-wrap` more than the file).
    pub bytes: u64,
    /// The file's own bytes (the payload, without any envelope).
    pub payload_bytes: u64,
    pub pages: u32,
    pub plan: Plan,
    pub final_state: Option<JobState>,
}

/// Everything ready to send.
pub struct Prepared {
    pub plan: Plan,
    pub payload: Arc<Vec<u8>>,
    pub pages: u32,
    pub name: String,
}

/// A `Vec` that refuses to grow past a limit (the whole encoded job).
struct CapWrite {
    buf: Vec<u8>,
    max: usize,
    hit: bool,
}

impl std::io::Write for CapWrite {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        if self.buf.len().saturating_add(data.len()) > self.max {
            self.hit = true;
            return Err(std::io::Error::other("output limit"));
        }
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn budget(ctx: &Ctx) -> Budget {
    Budget { time: ctx.job_budget, max_pages: ctx.max_pages, cancel: ctx.cancel.clone(), ..Default::default() }
}

fn job_name(path: &str, opts: &JobOptions) -> String {
    if opts.hide_name {
        return "Untitled".into();
    }
    opts.title.clone().unwrap_or_else(|| {
        Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "document".into())
    })
}

fn job_spec(plan: &Plan, opts: &JobOptions, ipp: bool) -> JobSpec {
    let mut j = JobSpec::new(plan.dpi.max(1), plan.media_pt, &plan.media.name);
    j.duplex = opts.duplex;
    // over IPP the copies go as an attribute; in raw data they are written here
    j.copies = if ipp { 1 } else { opts.copies };
    j.quality = match opts.quality {
        axross_printer_core::Quality::Draft => 3,
        axross_printer_core::Quality::Normal => 4,
        axross_printer_core::Quality::High => 5,
    };
    j
}

fn convert_page(p: Page, format: PixelFormat) -> Page {
    match format {
        PixelFormat::Rgb8 => p,
        PixelFormat::Gray8 => convert::to_gray(&p),
        PixelFormat::Mono1 => convert::to_mono(&p),
    }
}

/// Render the pages one at a time and encode them.
fn encode_raster(
    doc: &Document,
    plan: &Plan,
    spec: &PrinterSpec,
    caps: Option<&Capabilities>,
    opts: &JobOptions,
    ctx: &Ctx,
    ev: &mut dyn FnMut(Event),
) -> Result<(Vec<u8>, u32)> {
    let total_pages = doc.pages.len();
    let sel: Vec<usize> = opts.ranges.pages(total_pages as u32).into_iter().map(|p| p as usize - 1).collect();
    if sel.is_empty() {
        return Err(Error::Usage(format!(
            "the page range {} selects no page of this {}-page document",
            opts.ranges, total_pages
        )));
    }
    let (w, h) = plan.media.pixels(plan.dpi);
    let target =
        RenderTarget { width_px: w, height_px: h, dpi: plan.dpi, scaling: opts.scaling, orientation: opts.orientation };
    let b = budget(ctx);
    let ipp = spec.is_ipp();
    let job = job_spec(plan, opts, ipp);
    let total = sel.len();
    let mut err: Option<Error> = None;
    let mut done = 0u32;
    let ev_cell = std::cell::RefCell::new(&mut *ev);
    let stream = page_stream(doc, &sel, &target, &b)?;
    let pages = stream.map(|r| -> std::result::Result<Page, String> {
        match r {
            Ok(p) => {
                done += 1;
                (ev_cell.borrow_mut())(Event::Rendering { done, total: total as u32 });
                Ok(convert_page(p, plan.format))
            }
            Err(e) => {
                let s = e.to_string();
                err = Some(e);
                Err(s)
            }
        }
    });
    let mut cap = CapWrite { buf: Vec::new(), max: ctx.max_output.min(usize::MAX as u64) as usize, hit: false };
    let out = &mut cap;
    let res: std::result::Result<(), String> = match plan.language {
        Language::Pwg => {
            let back = caps.map(|c| SheetBack::parse(&c.pwg_sheet_back)).unwrap_or_default();
            axross_printer_raster::pwg::write_pwg(out, &job, back, total, pages)
        }
        Language::Urf => {
            // URF has no 1-bit mode: gray at most (the planner chose)
            axross_printer_raster::pwg::write_urf(out, &job, total, pages)
        }
        Language::Pclm => {
            let strip = caps.and_then(|c| c.pclm_strip_height).filter(|s| (1..=512).contains(s)).unwrap_or(16);
            let comp = match caps.and_then(|c| c.pclm_compression.first().map(String::as_str)) {
                Some("flate") => axross_printer_raster::pclm::Compression::Flate,
                Some("rle") => axross_printer_raster::pclm::Compression::Rle,
                _ => axross_printer_raster::pclm::Compression::Jpeg,
            };
            axross_printer_raster::pclm::write_pclm(
                out,
                &job,
                pages,
                &axross_printer_raster::pclm::PclmOptions { strip_height: strip, compression: comp, jpeg_quality: 85 },
            )
        }
        Language::Pclxl => axross_printer_raster::pclxl::write_pclxl(out, &job, pages),
        Language::Pcl => axross_printer_raster::pcl5::write_pcl5(out, &job, pages),
        Language::PostScript => axross_printer_raster::ps::write_ps(out, &job, total, pages),
        other => return Err(Error::Conversion(format!("{other} is not a raster language"))),
    };
    if let Some(e) = err {
        return Err(e);
    }
    if cap.hit {
        return Err(Error::Conversion(format!(
            "the encoded job is larger than {} MiB: lower the resolution, print fewer pages, or use a printer that takes PDF",
            ctx.max_output >> 20
        )));
    }
    res.map_err(Error::Conversion)?;
    Ok((cap.buf, total as u32))
}

/// Everything short of sending: read the file, check it, plan, convert.
pub fn prepare(
    spec: &PrinterSpec,
    caps: Option<&Capabilities>,
    path: &str,
    opts: &JobOptions,
    ctx: &Ctx,
    ev: &mut dyn FnMut(Event),
) -> Result<Prepared> {
    let bytes = read_input(path, 512 << 20)?;
    prepare_bytes(spec, caps, bytes, &job_name(path, opts), opts, ctx, ev)
}

/// Read a document, at most `max` bytes: a FIFO or /dev/zero has a length of
/// 0 and never ends, so the read itself is bounded.
fn read_input(path: &str, max: u64) -> Result<Vec<u8>> {
    let file = std::fs::File::open(path).map_err(|e| Error::Local(format!("{path}: {e}")))?;
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(file, max + 1), &mut bytes)
        .map_err(|e| Error::Local(format!("{path}: {e}")))?;
    if bytes.len() as u64 > max {
        return Err(Error::Conversion(format!("{path} is larger than {} MiB", max >> 20)));
    }
    Ok(bytes)
}

pub fn prepare_bytes(
    spec: &PrinterSpec,
    caps: Option<&Capabilities>,
    bytes: Vec<u8>,
    name: &str,
    opts: &JobOptions,
    ctx: &Ctx,
    ev: &mut dyn FnMut(Event),
) -> Result<Prepared> {
    let kind = sniff(&bytes);
    // the user's "send it as it is": the bytes go out untouched, whatever the
    // format; the scanner still looks (as the settings say), only text and
    // common images are not printer programs
    let asis_plan = if opts.as_is || opts.as_is_when_possible { Some(plan_job(spec, caps, kind, opts)?) } else { None };
    if let Some(probe) = asis_plan.filter(|p| p.mode == Mode::AsIs) {
        // Over IPP the printer is told the document format and reads a picture or a text as
        // that, so those are not looked at. On a raw transport (9100, LPD, USB) the same bytes
        // are read by the printer's own language detection: a PNG or a text file with a UEL
        // and PJL after the first kilobyte (all the sniffer looks at) is a job of its own.
        let trusted_format =
            spec.is_ipp() && matches!(kind, Kind::Jpeg | Kind::Png | Kind::PwgRaster | Kind::Urf | Kind::Text);
        if scan_wanted(ctx) && !trusted_format {
            check_passthrough(&bytes, ctx, ev)?;
        }
        let mut plan = probe;
        if opts.pjl_wrap && !spec.is_ipp() && axross_printer_render::sniff::skip_pjl(&bytes).len() != bytes.len() {
            plan.warnings.push("the file has its own PJL: it is not wrapped again".into());
        }
        ev(Event::Mode { as_is: true });
        ev(Event::Info(plan.describe()));
        for w in &plan.warnings {
            ev(Event::Info(format!("warning: {w}")));
        }
        return Ok(Prepared { plan, payload: Arc::new(bytes), pages: 0, name: name.to_string() });
    }
    // ready-made printer data is looked through first
    if scan_wanted(ctx) && kind.is_printer_language() {
        check_passthrough(&bytes, ctx, ev)?;
    }
    let probe_plan = plan_job(spec, caps, kind, opts)?;
    ev(Event::Mode { as_is: false });
    let b = budget(ctx);
    if kind.is_printer_language() {
        ev(Event::Info(probe_plan.describe()));
        return Ok(Prepared { plan: probe_plan, payload: Arc::new(bytes), pages: 0, name: name.to_string() });
    }
    // anything else that goes out as it is (a PDF to a PDF printer) is looked
    // through too: UEL and PJL inside a PDF are parsed by some printers
    if scan_wanted(ctx) && probe_plan.mode == Mode::Passthrough {
        check_passthrough(&bytes, ctx, ev)?;
    }
    ev(Event::Info("reading the document".into()));
    // the document keeps the one copy of the input; the payload shares it
    let doc = open_bytes(bytes, probe_plan.media_pt, &b)?;
    // pages of the document, for the plan and the reports
    let total = doc.pages.len() as u32;
    let plan = probe_plan;
    ev(Event::Info(plan.describe()));
    let (payload, pages) = match plan.mode {
        Mode::Passthrough => (doc.bytes.clone(), if plan.language == Language::Pdf { total } else { 1 }),
        Mode::WrapPdf => match doc.kind {
            Kind::Text => {
                (doc.as_pdf().cloned().ok_or_else(|| Error::Conversion("no PDF for the text".into()))?, total)
            }
            _ => (Arc::new(wrap::image_to_pdf(&doc, plan.media_pt, opts.scaling, opts.orientation, &b)?), 1),
        },
        // (handled above, before anything is read or rendered)
        Mode::AsIs => return Err(Error::Local("internal error: an as-is plan reached the renderer".into())),
        Mode::Raster => {
            let (v, n) = encode_raster(&doc, &plan, spec, caps, opts, ctx, ev)?;
            (Arc::new(v), n)
        }
    };
    // PJL-less PDF/text pass through: nothing else to do here
    Ok(Prepared { plan, payload, pages, name: name.to_string() })
}

/// Does the scanner run at all? Only when it is not off. (`--allow-printer-control`
/// in strict mode does not switch it off: the printer-control findings are then
/// warnings, and the dynamic-code check stays.)
fn scan_wanted(ctx: &Ctx) -> bool {
    !matches!(ctx.scan, ScanPolicy::Off)
}

/// The passthrough scanner (docs/SCANNER.md). By default its findings are a
/// warning (an event) and the file is sent. In strict mode named
/// printer-control operations are refused, and PostScript that can run code
/// the scanner cannot see is refused unless the user agreed for this job
/// (`allow_dynamic_ps`), and then a warning goes out as an event.
fn check_passthrough(bytes: &[u8], ctx: &Ctx, ev: &mut dyn FnMut(Event)) -> Result<()> {
    use axross_printer_core::error::{Refusal, RefusalKind};
    let f = scan::scan(bytes);
    let describe = |v: &[&scan::Finding]| -> (Vec<String>, usize) {
        (v.iter().take(5).map(|x| format!("{} at byte {}", x.what, x.offset)).collect(), v.len().saturating_sub(5))
    };
    let hard: Vec<&scan::Finding> = f.iter().filter(|x| x.class == scan::Class::Hard).collect();
    let dynamic: Vec<&scan::Finding> = f.iter().filter(|x| x.class == scan::Class::Dynamic).collect();
    let strict = ctx.scan == ScanPolicy::Strict;
    if !hard.is_empty() {
        let (reasons, more) = describe(&hard);
        if strict && !ctx.allow_printer_control {
            return Err(Error::Refused(Refusal { kind: RefusalKind::Control, reasons, more }));
        }
        ev(Event::ScanWarning(ScanWarning { control: true, reasons, more }));
    }
    if !dynamic.is_empty() {
        let (reasons, more) = describe(&dynamic);
        if strict && !ctx.allow_dynamic_ps {
            return Err(Error::Refused(Refusal { kind: RefusalKind::DynamicCode, reasons, more }));
        }
        ev(Event::ScanWarning(ScanWarning { control: false, reasons, more }));
    }
    Ok(())
}

/// Send prepared data over the printer's transport.
pub fn send(
    spec: &PrinterSpec,
    caps: Option<&Capabilities>,
    p: &Prepared,
    opts: &JobOptions,
    ctx: &Ctx,
    wait: bool,
    ev: &mut dyn FnMut(Event),
) -> Result<JobResult> {
    let total = p.payload.len() as u64;
    // what went out on the wire: the file, and with --pjl-wrap the envelope around it
    let mut wire = total;
    let deadline = Deadline::after(ctx.job_budget);
    let mut job_id = None;
    let mut final_state = None;
    match spec.uri.scheme {
        Scheme::Ipp | Scheme::Ipps => {
            let as_is = p.plan.mode == Mode::AsIs;
            // as it is: nothing is scaled here (a pure rendering option), the rest are job attributes
            let eff;
            let attr_opts = if as_is {
                eff = JobOptions { scaling: axross_printer_core::Scaling::Fit, ..opts.clone() };
                &eff
            } else {
                opts
            };
            let attrs = job_attributes(attr_opts, caps, p.plan.ranges_by_printer);
            let mime = p.plan.mime_override.as_deref().unwrap_or(p.plan.language.mime());
            // a format the printer does not list is sent anyway (warned about
            // when planned): Validate-Job would only refuse it first
            let unlisted = as_is
                && caps
                    .is_some_and(|c| !c.formats.is_empty() && !c.formats.iter().any(|f| f.eq_ignore_ascii_case(mime)));
            let payload = p.payload.clone();
            let name = p.name.clone();
            let id = spec.with_ipp(ctx, |c| {
                // an unsupported option fails before any data is sent
                if !unlisted && caps.is_none_or(|c| c.operations.is_empty() || c.operations.contains(&0x04)) {
                    c.validate_job(attrs.clone(), mime, &name)?;
                }
                ev(Event::Sending { sent: 0, total });
                let len = payload.len() as u64;
                let source = {
                    let payload = payload.clone();
                    move || -> Box<dyn std::io::Read + Send> { Box::new(ArcReader::new(payload.clone())) }
                };
                let id = c.print_job(attrs, mime, &name, &source, Some(len), deadline)?;
                // the job runs, but the printer did not take everything as asked
                let notes = c.take_notes();
                if !notes.is_empty() {
                    ev(Event::Info(format!(
                        "warning: the printer ignored or changed these options: {}",
                        notes.join(", ")
                    )));
                }
                Ok(id)
            })?;
            ev(Event::Sending { sent: total, total });
            job_id = (id > 0).then_some(id);
            ev(Event::Sent { job_id });
            if wait && let Some(id) = job_id {
                final_state = Some(wait_for_job(spec, ctx, id, ev)?);
            }
        }
        Scheme::Socket => {
            let data = pjl_wrap(spec, p, opts)?;
            wire = data.len() as u64;
            let mut last = 0u64;
            axross_printer_raw::send_raw(&spec.uri, &data[..], deadline, &ctx.cancel, &mut |n| {
                if n - last > 256 * 1024 || n == data.len() as u64 {
                    last = n;
                    ev(Event::Sending { sent: n, total: data.len() as u64 });
                }
            })?;
            ev(Event::Sent { job_id: None });
        }
        Scheme::Lpd => {
            let data = pjl_wrap(spec, p, opts)?;
            wire = data.len() as u64;
            let user = std::env::var("USER").unwrap_or_else(|_| "user".into());
            ev(Event::Sending { sent: 0, total: data.len() as u64 });
            axross_printer_raw::lpd::send_lpd(&spec.uri, &data[..], &p.name, &user, deadline, &ctx.cancel)?;
            ev(Event::Sending { sent: data.len() as u64, total: data.len() as u64 });
            ev(Event::Sent { job_id: None });
        }
        Scheme::Usb => {
            let printer = axross_printer_usb::find(&spec.uri)?;
            let data = pjl_wrap(spec, p, opts)?;
            let n = data.len() as u64;
            wire = n;
            axross_printer_usb::send(&printer, data, deadline, &ctx.cancel, &mut |sent| {
                ev(Event::Sending { sent, total: n })
            })?;
            ev(Event::Sent { job_id: None });
        }
    }
    Ok(JobResult { job_id, bytes: wire, payload_bytes: total, pages: p.pages, plan: p.plan.clone(), final_state })
}

/// The job wrapped in PJL when the profile says so (never for data that
/// already carries its own PJL).
fn pjl_wrap(spec: &PrinterSpec, p: &Prepared, opts: &JobOptions) -> Result<Arc<Vec<u8>>> {
    if p.plan.mode == Mode::AsIs {
        // as it is: the bytes only, whatever the profile says; only with
        // --pjl-wrap the envelope (UEL, JOB, EOJ), and no ENTER LANGUAGE
        if !opts.pjl_wrap || axross_printer_render::sniff::skip_pjl(&p.payload).len() != p.payload.len() {
            return Ok(p.payload.clone());
        }
        let job = PjlJob {
            name: p.name.clone(),
            language: None,
            copies: (opts.copies > 1).then_some(opts.copies),
            duplex: (opts.duplex != axross_printer_core::Duplex::Off).then_some(opts.duplex),
            paper: opts.media.as_deref().and_then(axross_printer_raw::pjl::paper_name).map(str::to_string),
            resolution: None,
        };
        return job.wrap(&p.payload).map(Arc::new);
    }
    let lang = p.plan.language;
    if !spec.saved.pjl
        || lang.pjl_language().is_none()
        || axross_printer_render::sniff::skip_pjl(&p.payload).len() != p.payload.len()
    {
        return Ok(p.payload.clone());
    }
    let job = PjlJob {
        name: p.name.clone(),
        language: Some(lang),
        copies: None,
        duplex: None,
        paper: axross_printer_raw::pjl::paper_name(&p.plan.media.name).map(str::to_string),
        resolution: None,
    };
    let _ = opts;
    job.wrap(&p.payload).map(Arc::new)
}

fn wait_for_job(spec: &PrinterSpec, ctx: &Ctx, id: u32, ev: &mut dyn FnMut(Event)) -> Result<JobState> {
    let end = Deadline::after(Duration::from_secs(120));
    let mut last = JobState::Unknown;
    loop {
        if ctx.cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let j = spec.with_ipp(ctx, |c| c.get_job(id))?;
        if j.state != last {
            last = j.state;
            ev(Event::State(j.state));
        }
        if j.state.is_final() {
            return Ok(j.state);
        }
        if end.expired() {
            return Ok(j.state);
        }
        std::thread::sleep(Duration::from_millis(800));
    }
}

struct ArcReader {
    data: Arc<Vec<u8>>,
    pos: usize,
}

impl ArcReader {
    fn new(data: Arc<Vec<u8>>) -> Self {
        ArcReader { data, pos: 0 }
    }
}

impl std::io::Read for ArcReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = buf.len().min(self.data.len() - self.pos);
        buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

/// Print one file: capabilities, plan, convert, send, record.
pub fn print_file(
    spec: &PrinterSpec,
    path: &str,
    opts: &JobOptions,
    ctx: &Ctx,
    wait: bool,
    ev: &mut dyn FnMut(Event),
) -> Result<JobResult> {
    let caps = if spec.is_ipp() { Some(spec.with_ipp(ctx, |c| c.capabilities())?.0) } else { None };
    let prepared = prepare(spec, caps.as_ref(), path, opts, ctx, ev)?;
    let r = send(spec, caps.as_ref(), &prepared, opts, ctx, wait, ev);
    let entry = history::Entry {
        time: history::now(),
        printer: spec.name.clone(),
        name: prepared.name.clone(),
        pages: prepared.pages,
        bytes: prepared.payload.len() as u64,
        job_id: r.as_ref().ok().and_then(|j| j.job_id),
        result: match &r {
            Ok(_) => "sent".into(),
            Err(e) => axross_printer_core::text::sanitize(&e.to_string(), 120),
        },
    };
    history::record(&ctx.store(), &entry);
    r
}

/// A low-resolution look at what will be printed: the page rendered onto the
/// medium (the same layout the real job uses), as RGB.
pub fn preview(
    path: &str,
    spec: Option<&PrinterSpec>,
    caps: Option<&Capabilities>,
    opts: &JobOptions,
    page: u32,
    max_px: u32,
    ctx: &Ctx,
) -> Result<(Page, u32)> {
    // the size is looked at BEFORE anything is read: a preview never holds more than its cap,
    // and a pipe or a device named x.pdf is no file to preview
    let md = std::fs::metadata(path).map_err(|e| Error::Local(format!("{path}: {e}")))?;
    if !md.is_file() {
        return Err(Error::Conversion(format!("{path} is not a plain file")));
    }
    let b = Budget::preview(ctx.job_budget.min(Duration::from_secs(60)), ctx.cancel.clone());
    if md.len() > b.max_input_bytes {
        return Err(Error::Conversion(format!(
            "{} is too large for a preview (more than {} MiB)",
            axross_printer_core::text::sanitize(path, 80),
            b.max_input_bytes >> 20
        )));
    }
    let bytes = read_input(path, b.max_input_bytes)?;
    let media = match &opts.media {
        Some(m) => axross_printer_core::job::MediaSize::resolve(m)?,
        None => caps
            .and_then(|c| axross_printer_core::job::MediaSize::from_pwg(&c.media_default))
            .or_else(|| {
                spec.and_then(|s| {
                    s.saved.paper.as_deref().and_then(|p| axross_printer_core::job::MediaSize::resolve(p).ok())
                })
            })
            .unwrap_or_else(|| axross_printer_core::job::MediaSize::resolve("a4").expect("a4")),
    };
    let pt = ((media.w as f64 * 72.0 / 2540.0).round() as u32, (media.h as f64 * 72.0 / 2540.0).round() as u32);
    let doc = open_bytes(bytes, pt, &b)?;
    if doc.pages.is_empty() {
        return Err(Error::Conversion("this is printer data: there is nothing to preview".into()));
    }
    let total = doc.pages.len() as u32;
    let idx = (page.min(total.saturating_sub(1))) as usize;
    // landscape pages turn like they will on paper: the medium's orientation decides
    let scale = max_px as f64 / pt.0.max(pt.1) as f64;
    let (w, h) = (((pt.0 as f64 * scale).round() as u32).max(8), ((pt.1 as f64 * scale).round() as u32).max(8));
    let dpi = ((72.0 * scale).round() as u32).max(10);
    let target = RenderTarget { width_px: w, height_px: h, dpi, scaling: opts.scaling, orientation: opts.orientation };
    let mut v = if doc.kind == Kind::Jpeg || doc.kind == Kind::Png {
        render_pages(&doc, &[0], &target, &b)?
    } else {
        render_pages(&doc, &[idx], &target, &b)?
    };
    Ok((v.remove(0), total))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pjl_is_not_doubled() {
        let spec = PrinterSpec {
            name: "p".into(),
            uri: axross_printer_core::PrinterUri::parse("socket://h").unwrap(),
            saved: axross_printer_core::store::SavedPrinter {
                name: "p".into(),
                uri: "socket://h".into(),
                language: Some(Language::Pclxl),
                pjl: true,
                ..Default::default()
            },
        };
        let mk = |payload: &[u8]| Prepared {
            plan: Plan {
                language: Language::Pclxl,
                mode: Mode::Raster,
                dpi: 300,
                format: PixelFormat::Gray8,
                media: axross_printer_core::job::MediaSize::resolve("a4").unwrap(),
                media_pt: (595, 842),
                ranges_by_printer: false,
                copies_in_data: true,
                notes: vec![],
                warnings: vec![],
                mime_override: None,
                protocol: "raw 9100",
            },
            payload: Arc::new(payload.to_vec()),
            pages: 1,
            name: "t".into(),
        };
        let w = pjl_wrap(&spec, &mk(b") HP-PCL XL;2;0\n"), &JobOptions::default()).unwrap();
        assert!(
            w.starts_with(b"\x1b%-12345X@PJL JOB NAME=\"t\"")
                && w.windows(26).any(|x| x == b"@PJL ENTER LANGUAGE=PCLXL\r")
        );
        let already = b"\x1b%-12345X@PJL ENTER LANGUAGE=PCLXL\r\n) HP-PCL XL;2;0\n".to_vec();
        assert_eq!(*pjl_wrap(&spec, &mk(&already), &JobOptions::default()).unwrap(), already);
    }

    #[cfg(unix)]
    #[test]
    fn an_endless_input_is_cut_off_at_the_limit() {
        let t = std::time::Instant::now();
        let e = read_input("/dev/zero", 1 << 20).unwrap_err();
        assert!(matches!(&e, Error::Conversion(m) if m.contains("larger than 1 MiB")), "{e:?}");
        assert!(t.elapsed().as_secs() < 5);
        // a normal file is read whole
        let p = std::env::temp_dir().join(format!("axp-read-{}", std::process::id()));
        std::fs::write(&p, b"abc").unwrap();
        assert_eq!(read_input(p.to_str().unwrap(), 10).unwrap(), b"abc");
        assert!(read_input(p.to_str().unwrap(), 2).is_err());
        let _ = std::fs::remove_file(&p);
        assert!(matches!(read_input("/nonexistent/x", 10), Err(Error::Local(_))));
    }
}
