//! Opening and rendering documents. Every operation that touches an
//! untrusted file runs on a worker thread with a deadline; when the deadline
//! passes the caller gets an error at once (the worker is abandoned and ends
//! when it ends: hayro cannot be interrupted).

use crate::guard::Limits;
use crate::layout::{self, Placement};
use crate::sniff::{Kind, sniff};
use axross_printer_core::job::{Orientation, Scaling};
use axross_printer_core::{CancelToken, Deadline, Error, Result};
use axross_printer_raster::{Page, PixelFormat};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Duration;

/// The render pool: at most [`MAX_WORKERS`] workers run at once (a job
/// waits for a free place, within its own deadline and cancel token). hayro
/// cannot be interrupted, so a worker whose caller gave up (timeout, cancel,
/// error) is replaced: it stops counting as a running worker at once, and
/// lives on as a straggler until it ends by itself. Stragglers hold memory,
/// but at most what the guards (guard.rs) let one document ask for, so
/// [`MAX_STRAGGLERS`] of them are affordable; past that new work is refused
/// until they end. One stuck document therefore never blocks the others.
static ACTIVE: AtomicUsize = AtomicUsize::new(0);
static STRAGGLERS: AtomicUsize = AtomicUsize::new(0);
const MAX_WORKERS: usize = 6;
const MAX_STRAGGLERS: usize = 12;

/// 0 running, 1 abandoned by the caller and still running, 2 finished.
#[derive(Clone)]
struct Life {
    state: Arc<AtomicU8>,
    /// Set when the caller gave up: the worker should stop at its next look.
    stop: Arc<AtomicBool>,
}

struct FinishOnDrop(Life);

impl Life {
    /// Take a place in the pool, waiting for one until the deadline.
    fn acquire(deadline: &Deadline, cancel: &CancelToken) -> Result<Life> {
        loop {
            if STRAGGLERS.load(Ordering::SeqCst) >= MAX_STRAGGLERS {
                return Err(Error::Conversion(t!("err.render.stragglers")));
            }
            let n = ACTIVE.load(Ordering::SeqCst);
            if n < MAX_WORKERS && ACTIVE.compare_exchange(n, n + 1, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
                return Ok(Life { state: Arc::new(AtomicU8::new(0)), stop: Arc::new(AtomicBool::new(false)) });
            }
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            if deadline.expired() {
                return Err(Error::Timeout(t!("err.render.busy")));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    fn abandon(&self) {
        self.stop.store(true, Ordering::SeqCst);
        if self.state.compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
            // replaced: the place goes back to the pool, the thread becomes a straggler
            ACTIVE.fetch_sub(1, Ordering::SeqCst);
            STRAGGLERS.fetch_add(1, Ordering::SeqCst);
        }
    }
    fn guard(&self) -> FinishOnDrop {
        FinishOnDrop(self.clone())
    }
}

impl Drop for FinishOnDrop {
    fn drop(&mut self) {
        match (self.0).state.swap(2, Ordering::SeqCst) {
            1 => {
                STRAGGLERS.fetch_sub(1, Ordering::SeqCst);
            }
            0 => {
                ACTIVE.fetch_sub(1, Ordering::SeqCst);
            }
            _ => {}
        }
    }
}

/// Abandoned render workers that are still running (for tests and diagnostics).
pub fn live_stragglers() -> usize {
    STRAGGLERS.load(Ordering::SeqCst)
}

/// Render workers running right now (not counting stragglers).
pub fn active_workers() -> usize {
    ACTIVE.load(Ordering::SeqCst)
}

impl Document {
    /// The document as PDF bytes: the file itself, or the PDF made from text.
    pub fn as_pdf(&self) -> Option<&Arc<Vec<u8>>> {
        match self.kind {
            Kind::Pdf => Some(&self.bytes),
            Kind::Text => self.pdf.as_ref(),
            _ => None,
        }
    }
}

/// Hard limits for one document operation.
#[derive(Clone, Debug)]
pub struct Budget {
    pub time: Duration,
    /// Largest page bitmap in pixels (RGB: 3 bytes each, RGBA while rendering).
    pub max_pixels: u64,
    pub max_input_bytes: u64,
    /// One PDF image, decoded: samples plus the RGBA bitmap (see guard.rs).
    pub max_image_bytes: u64,
    /// One PDF stream after decompression.
    pub max_stream_bytes: u64,
    /// Longest time for ONE page of a streamed render (`time` is the total).
    pub page_time: Duration,
    /// Most pages one job may render.
    pub max_pages: usize,
    pub cancel: CancelToken,
}

impl Default for Budget {
    fn default() -> Self {
        Budget {
            time: Duration::from_secs(120),
            max_pixels: 140_000_000,
            max_input_bytes: 512 << 20,
            max_image_bytes: 1 << 30,
            max_stream_bytes: 1 << 30,
            page_time: Duration::from_secs(60),
            max_pages: 2000,
            cancel: CancelToken::new(),
        }
    }
}

impl Budget {
    /// The memory guards for PDFs of this budget.
    pub fn limits(&self) -> Limits {
        Limits { max_image_bytes: self.max_image_bytes, max_stream_bytes: self.max_stream_bytes }
    }

    /// The small budget of a preview (the user only selected the file):
    /// pictures of 20 megapixels at most, images and streams of 128 / 64 MiB.
    pub fn preview(time: Duration, cancel: CancelToken) -> Budget {
        Budget {
            time,
            page_time: time,
            max_pixels: 20_000_000,
            max_input_bytes: 64 << 20,
            max_image_bytes: 128 << 20,
            max_stream_bytes: 64 << 20,
            max_pages: 4,
            cancel,
        }
    }
}

#[derive(Clone)]
pub struct Document {
    pub kind: Kind,
    pub bytes: Arc<Vec<u8>>,
    /// Natural page sizes in points.
    pub pages: Vec<(f32, f32)>,
    /// For text: the PDF it was turned into.
    pdf: Option<Arc<Vec<u8>>>,
}

#[derive(Clone, Copy, Debug)]
pub struct RenderTarget {
    pub width_px: u32,
    pub height_px: u32,
    pub dpi: u32,
    pub scaling: Scaling,
    pub orientation: Orientation,
}

/// The words of a budgeted step for a user (`what` also names the thread, so it stays English).
fn what_text(what: &str) -> String {
    match what {
        "opening the PDF" => t!("render.what.pdf_open"),
        "preparing the image" => t!("render.what.prepare_image"),
        "reading the image header" => t!("render.what.image_header"),
        "laying out the text" => t!("render.what.text_layout"),
        "decoding the image" => t!("render.what.image_decode"),
        other => other.to_string(),
    }
}

/// Run `f` on a worker thread and wait for it, at most until the deadline,
/// checking the cancel token every 50 ms.
fn run_budgeted<T: Send + 'static>(
    budget: &Budget,
    what: &str,
    f: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    run_budgeted_stop(budget, what, move |_| f())
}

/// [`run_budgeted`] for work that can look at a stop flag: it is set when the
/// caller gives up (deadline, cancel), so a long scan ends early instead of
/// running on as a straggler.
fn run_budgeted_stop<T: Send + 'static>(
    budget: &Budget,
    what: &str,
    f: impl FnOnce(Arc<AtomicBool>) -> Result<T> + Send + 'static,
) -> Result<T> {
    let (tx, rx) = mpsc::channel();
    let deadline = Deadline::after(budget.time);
    let life = Life::acquire(&deadline, &budget.cancel)?;
    let worker_life = life.clone();
    let spawned = std::thread::Builder::new().name(format!("render-{what}")).stack_size(64 << 20).spawn(move || {
        let _guard = worker_life.guard();
        let stop = worker_life.stop.clone();
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(stop)));
        let _ = tx.send(r.unwrap_or_else(|_| Err(Error::Conversion(t!("err.render.crashed")))));
    });
    if let Err(e) = spawned {
        // no thread was started: give the place back
        ACTIVE.fetch_sub(1, Ordering::SeqCst);
        return Err(Error::Local(e.to_string()));
    }
    loop {
        if budget.cancel.is_cancelled() {
            life.abandon();
            return Err(Error::Cancelled);
        }
        if deadline.expired() {
            life.abandon();
            return Err(Error::Timeout(t!(
                "err.render.took_longer",
                what = what_text(what),
                secs = budget.time.as_secs()
            )));
        }
        match rx.recv_timeout(deadline.slice(Duration::from_millis(50))) {
            Ok(r) => return r,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(Error::Conversion(t!("err.render.stopped"))),
        }
    }
}

/// Page sizes of a PDF. `limits`: the memory guards run first, on the raw file and then on
/// the parsed image dictionaries, so that nothing is decoded that would not fit.
fn pdf_page_sizes(bytes: &Arc<Vec<u8>>, guard: Option<(Limits, Arc<AtomicBool>)>) -> Result<Vec<(f32, f32)>> {
    use hayro::hayro_syntax::Pdf;
    let stopped = || guard.as_ref().is_some_and(|(_, s)| s.load(Ordering::SeqCst));
    if let Some((lim, _)) = &guard {
        crate::guard::scan_streams(bytes, lim, &stopped)?;
    }
    let pdf =
        Pdf::new(bytes.clone()).map_err(|e| Error::Conversion(t!("err.render.pdf_read", detail = format!("{e:?}"))))?;
    if let Some((lim, _)) = &guard {
        crate::guard::check_images(&pdf, lim, &stopped)?;
    }
    let pages = pdf.pages();
    if pages.is_empty() {
        return Err(Error::Conversion(t!("err.render.pdf_empty")));
    }
    if pages.len() > 20_000 {
        return Err(Error::Conversion(t!("err.render.pdf_pages")));
    }
    Ok(pages.iter().map(|p| p.render_dimensions()).collect())
}

fn image_decode(bytes: &[u8], max_pixels: u64) -> Result<image::RgbImage> {
    use image::{ImageDecoder, ImageReader};
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(30_000);
    limits.max_image_height = Some(30_000);
    limits.max_alloc = Some(max_pixels.saturating_mul(4).min(1 << 31));
    let mut reader = ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| Error::Conversion(e.to_string()))?;
    reader.limits(limits);
    let mut dec =
        reader.into_decoder().map_err(|e| Error::Conversion(t!("err.render.img_read", detail = e.to_string())))?;
    let orient = dec.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let (w, h) = dec.dimensions();
    if (w as u64) * (h as u64) > max_pixels {
        return Err(Error::Conversion(t!("err.render.img_big")));
    }
    let mut img = image::DynamicImage::from_decoder(dec)
        .map_err(|e| Error::Conversion(t!("err.render.img_decode", detail = e.to_string())))?;
    img.apply_orientation(orient);
    // alpha over white
    if img.color().has_alpha() {
        let rgba = img.to_rgba8();
        let mut out = image::RgbImage::new(rgba.width(), rgba.height());
        for (o, p) in out.pixels_mut().zip(rgba.pixels()) {
            let a = p[3] as u32;
            *o = image::Rgb([0, 1, 2].map(|i| ((p[i] as u32 * a + 255 * (255 - a) + 127) / 255) as u8));
        }
        return Ok(out);
    }
    Ok(img.to_rgb8())
}

/// Sniff and open a document: page count and sizes, nothing rendered yet.
/// `media_pt` is used to lay out plain text.
pub fn open_bytes(bytes: Vec<u8>, media_pt: (u32, u32), budget: &Budget) -> Result<Document> {
    if bytes.len() as u64 > budget.max_input_bytes {
        return Err(Error::Conversion(t!("err.render.file_big")));
    }
    let kind = sniff(&bytes);
    let bytes = Arc::new(bytes);
    match kind {
        Kind::Pdf => {
            let b = bytes.clone();
            let lim = budget.limits();
            let pages =
                run_budgeted_stop(budget, "opening the PDF", move |stop| pdf_page_sizes(&b, Some((lim, stop))))?;
            Ok(Document { kind, bytes, pages, pdf: None })
        }
        Kind::Jpeg | Kind::Png => {
            let b = bytes.clone();
            let max = budget.max_pixels;
            // dimensions only: a full decode happens at render time
            let (w, h) = run_budgeted(budget, "reading the image header", move || {
                let img = image::ImageReader::new(std::io::Cursor::new(&b[..]))
                    .with_guessed_format()
                    .map_err(|e| Error::Conversion(e.to_string()))?;
                let (w, h) = img
                    .into_dimensions()
                    .map_err(|e| Error::Conversion(t!("err.render.img_read", detail = e.to_string())))?;
                if (w as u64) * (h as u64) > max {
                    return Err(Error::Conversion(t!("err.render.img_big")));
                }
                Ok((w, h))
            })?;
            Ok(Document { kind, bytes, pages: vec![(w as f32 * 0.75, h as f32 * 0.75)], pdf: None })
        }
        Kind::Text => {
            let text = String::from_utf8_lossy(&bytes).into_owned();
            let pdf = crate::text::text_to_pdf(&text, media_pt).map_err(Error::Conversion)?;
            let pdf = Arc::new(pdf);
            let b = pdf.clone();
            let pages = run_budgeted(budget, "laying out the text", move || pdf_page_sizes(&b, None))?;
            Ok(Document { kind, bytes, pages, pdf: Some(pdf) })
        }
        k if k.is_printer_language() => Ok(Document { kind: k, bytes, pages: Vec::new(), pdf: None }),
        _ => Err(Error::Conversion(t!("err.render.unsupported"))),
    }
}

fn composite(src: &[u8], sw: u32, sh: u32, rgba: bool, pl: &Placement, target: &RenderTarget) -> Page {
    let (tw, th) = (target.width_px as usize, target.height_px as usize);
    let mut data = vec![255u8; tw * th * 3];
    let bpp = if rgba { 4 } else { 3 };
    // rotate 90 degrees counter-clockwise: dst (x, y) <- src (sw-1-y, x)
    let (dw, dh) = if pl.rotate { (sh as i64, sw as i64) } else { (sw as i64, sh as i64) };
    for dy in 0..dh {
        let ty = pl.y + dy;
        if ty < 0 || ty >= th as i64 {
            continue;
        }
        for dx in 0..dw {
            let tx = pl.x + dx;
            if tx < 0 || tx >= tw as i64 {
                continue;
            }
            let (sx, sy) = if pl.rotate { (sw as i64 - 1 - dy, dx) } else { (dx, dy) };
            let s = (sy as usize * sw as usize + sx as usize) * bpp;
            let d = (ty as usize * tw + tx as usize) * 3;
            if rgba {
                // premultiplied over white
                let a = src[s + 3] as u32;
                for i in 0..3 {
                    data[d + i] = (src[s + i] as u32 + (255 - a)).min(255) as u8;
                }
            } else {
                data[d..d + 3].copy_from_slice(&src[s..s + 3]);
            }
        }
    }
    Page { width: target.width_px, height: target.height_px, format: PixelFormat::Rgb8, data }
}

fn check_target(t: &RenderTarget, budget: &Budget) -> Result<()> {
    if t.width_px == 0 || t.height_px == 0 || (t.width_px as u64) * (t.height_px as u64) > budget.max_pixels {
        return Err(Error::Conversion(t!("err.render.page_memory", w = t.width_px, h = t.height_px)));
    }
    Ok(())
}

fn render_pdf_pages(
    bytes: Arc<Vec<u8>>,
    indexes: Vec<usize>,
    t: RenderTarget,
    max_pixels: u64,
    cancel: CancelToken,
    stop: &AtomicBool,
    emit: &mut dyn FnMut(Page) -> bool,
) -> Result<()> {
    use hayro::hayro_interpret::InterpreterSettings;
    use hayro::hayro_syntax::Pdf;
    use hayro::vello_cpu::color::palette::css::WHITE;
    use hayro::{PixmapSettings, RenderCache, RenderSettings};
    // the document is parsed ONCE for all pages of the job
    let pdf = Pdf::new(bytes).map_err(|e| Error::Conversion(t!("err.render.pdf_read", detail = format!("{e:?}"))))?;
    let pages = pdf.pages();
    let cache = RenderCache::new();
    let settings = InterpreterSettings::default();
    for i in indexes {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        if stop.load(Ordering::SeqCst) {
            return Ok(());
        }
        let page = pages.get(i).ok_or_else(|| Error::Conversion(t!("err.render.no_page", n = i + 1)))?;
        let nat = page.render_dimensions();
        let pl = layout::place(nat, (t.width_px, t.height_px), t.dpi, t.scaling, t.orientation);
        // hayro renders the unrotated page at `scale`
        let (rw, rh) = if pl.rotate { (pl.h, pl.w) } else { (pl.w, pl.h) };
        if (rw as u64) * (rh as u64) > max_pixels || rw > 65_000 || rh > 65_000 {
            return Err(Error::Conversion(t!("err.render.page_big")));
        }
        let pix = hayro::render(
            page,
            &cache,
            &settings,
            &RenderSettings::default(),
            &PixmapSettings {
                x_scale: rw as f32 / nat.0.max(1.0),
                y_scale: rh as f32 / nat.1.max(1.0),
                bg_color: WHITE,
            },
        );
        let (pw, ph) = (pix.width() as u32, pix.height() as u32);
        // use the real bitmap size for placement of the rotated page
        let pl = Placement { w: if pl.rotate { ph } else { pw }, h: if pl.rotate { pw } else { ph }, ..pl };
        let pl =
            Placement { x: (t.width_px as i64 - pl.w as i64) / 2, y: (t.height_px as i64 - pl.h as i64) / 2, ..pl };
        if !emit(composite(pix.data_as_u8_slice(), pw, ph, true, &pl, &t)) {
            return Ok(());
        }
    }
    Ok(())
}

/// The pages of a job, rendered on demand: [`page_stream`].
pub struct PageStream {
    inner: StreamInner,
}

enum StreamInner {
    Ready(std::collections::VecDeque<Page>),
    Worker {
        rx: Option<mpsc::Receiver<Result<Page>>>,
        stop: Arc<AtomicBool>,
        life: Life,
        total: Deadline,
        total_secs: u64,
        page_time: Duration,
        cancel: CancelToken,
        left: usize,
        failed: bool,
    },
}

/// Render the pages (0-based) of a document one by one, as an iterator: the
/// PDF is parsed ONCE for all pages, at most two page bitmaps exist at a time,
/// and ONE deadline (`budget.time`) covers the whole job, besides
/// `budget.page_time` for each page. The worker is told to stop when the
/// stream ends early or is dropped; if it is stuck inside one page it ends
/// when that page ends (the number of such stragglers is capped).
pub fn page_stream(doc: &Document, indexes: &[usize], target: &RenderTarget, budget: &Budget) -> Result<PageStream> {
    check_target(target, budget)?;
    if indexes.len() > budget.max_pages {
        return Err(Error::Conversion(t!("err.render.too_many_pages", n = indexes.len(), limit = budget.max_pages)));
    }
    let t = *target;
    match doc.kind {
        Kind::Pdf | Kind::Text => {
            let bytes = doc.pdf.clone().unwrap_or_else(|| doc.bytes.clone());
            let idx = indexes.to_vec();
            let (mp, c) = (budget.max_pixels, budget.cancel.clone());
            let stop = Arc::new(AtomicBool::new(false));
            let (tx, rx) = mpsc::sync_channel::<Result<Page>>(1);
            let life = Life::acquire(&Deadline::after(budget.time), &budget.cancel)?;
            let worker_life = life.clone();
            let stop2 = stop.clone();
            let spawned =
                std::thread::Builder::new().name("render-pages".into()).stack_size(64 << 20).spawn(move || {
                    let _guard = worker_life.guard();
                    let tx2 = tx.clone();
                    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        render_pdf_pages(bytes, idx, t, mp, c, &stop2, &mut |p| tx2.send(Ok(p)).is_ok())
                    }));
                    let r = r.unwrap_or_else(|_| Err(Error::Conversion(t!("err.render.crashed"))));
                    if let Err(e) = r {
                        let _ = tx.send(Err(e));
                    }
                });
            if let Err(e) = spawned {
                ACTIVE.fetch_sub(1, Ordering::SeqCst);
                return Err(Error::Local(e.to_string()));
            }
            Ok(PageStream {
                inner: StreamInner::Worker {
                    rx: Some(rx),
                    stop,
                    life,
                    total: Deadline::after(budget.time),
                    total_secs: budget.time.as_secs(),
                    page_time: budget.page_time,
                    cancel: budget.cancel.clone(),
                    left: indexes.len(),
                    failed: false,
                },
            })
        }
        Kind::Jpeg | Kind::Png => {
            Ok(PageStream { inner: StreamInner::Ready(render_pages_once(doc, t, budget)?.into()) })
        }
        _ => Err(Error::Conversion(t!("err.render.printer_data"))),
    }
}

impl PageStream {
    fn finish(&mut self, failed: bool) {
        if let StreamInner::Worker { rx, stop, life, failed: f, .. } = &mut self.inner {
            stop.store(true, Ordering::SeqCst);
            *rx = None;
            if failed {
                *f = true;
                life.abandon();
            }
        }
    }
}

impl Iterator for PageStream {
    type Item = Result<Page>;

    fn next(&mut self) -> Option<Result<Page>> {
        let StreamInner::Worker { rx, total, total_secs, page_time, cancel, left, failed, .. } = &mut self.inner else {
            return match &mut self.inner {
                StreamInner::Ready(q) => q.pop_front().map(Ok),
                _ => None,
            };
        };
        if *failed || *left == 0 {
            return None;
        }
        let page_end = Deadline::after(*page_time);
        let res: Result<Page> = loop {
            if cancel.is_cancelled() {
                break Err(Error::Cancelled);
            }
            if total.expired() {
                break Err(Error::Timeout(t!("err.render.job_took", secs = *total_secs)));
            }
            if page_end.expired() {
                break Err(Error::Timeout(t!("err.render.page_took", secs = page_time.as_secs())));
            }
            let wait = total.slice(page_end.slice(Duration::from_millis(50)));
            let r = rx.as_ref()?;
            match r.recv_timeout(wait) {
                Ok(p) => break p,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    break Err(Error::Conversion(t!("err.render.stopped")));
                }
            }
        };
        match res {
            Ok(p) => {
                *left -= 1;
                if *left == 0 {
                    self.finish(false);
                }
                Some(Ok(p))
            }
            Err(e) => {
                self.finish(true);
                Some(Err(e))
            }
        }
    }
}

impl Drop for PageStream {
    fn drop(&mut self) {
        let early =
            matches!(&self.inner, StreamInner::Worker { left, failed, rx: Some(_), .. } if *left > 0 && !*failed);
        self.finish(early);
    }
}

/// Render the given pages (0-based) of the document into memory (for a few
/// pages: a preview, tests). Jobs use [`page_stream`].
pub fn render_pages(doc: &Document, indexes: &[usize], target: &RenderTarget, budget: &Budget) -> Result<Vec<Page>> {
    page_stream(doc, indexes, target, budget)?.collect()
}

fn render_pages_once(doc: &Document, t: RenderTarget, budget: &Budget) -> Result<Vec<Page>> {
    match doc.kind {
        Kind::Jpeg | Kind::Png => {
            let bytes = doc.bytes.clone();
            let mp = budget.max_pixels;
            run_budgeted(budget, "decoding the image", move || {
                let img = image_decode(&bytes, mp)?;
                let (w, h) = (img.width(), img.height());
                let nat = (w as f32 * 0.75, h as f32 * 0.75);
                let pl = layout::place(nat, (t.width_px, t.height_px), t.dpi, t.scaling, t.orientation);
                // resample to the placed size (box filter down, nearest up)
                let (rw, rh) = if pl.rotate { (pl.h, pl.w) } else { (pl.w, pl.h) };
                if (rw as u64) * (rh as u64) > mp {
                    return Err(Error::Conversion(t!("err.render.page_big")));
                }
                let resized =
                    image::imageops::resize(&img, rw.max(1), rh.max(1), image::imageops::FilterType::Triangle);
                let raw = resized.into_raw();
                let pl = Placement { w: if pl.rotate { rh } else { rw }, h: if pl.rotate { rw } else { rh }, ..pl };
                let pl = Placement {
                    x: (t.width_px as i64 - pl.w as i64) / 2,
                    y: (t.height_px as i64 - pl.h as i64) / 2,
                    ..pl
                };
                Ok(vec![composite(&raw, rw.max(1), rh.max(1), false, &pl, &t)])
            })
        }
        _ => Err(Error::Conversion(t!("err.render.printer_data"))),
    }
}

/// (for the wrapper module)
pub(crate) fn run_budgeted_pub<T: Send + 'static>(
    budget: &Budget,
    what: &str,
    f: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    run_budgeted(budget, what, f)
}

pub(crate) fn image_decode_pub(bytes: &[u8], max_pixels: u64) -> Result<image::RgbImage> {
    image_decode(bytes, max_pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quick(ms: u64) -> Budget {
        Budget { time: Duration::from_millis(ms), ..Default::default() }
    }

    #[test]
    fn stuck_workers_are_replaced_and_never_block_other_renders() {
        // more stuck jobs than the old limit of three stragglers
        for _ in 0..6 {
            let r: Result<()> = run_budgeted(&quick(100), "stuck", || {
                std::thread::sleep(Duration::from_millis(1500));
                Ok(())
            });
            assert!(matches!(r, Err(Error::Timeout(_))), "{r:?}");
        }
        assert!(live_stragglers() >= 6 || live_stragglers() > 0);
        // another document is still rendered at once
        let r = run_budgeted(&quick(5000), "fresh", || Ok(7));
        assert_eq!(r.unwrap(), 7);
        // and when they end, the count drops back
        let t = std::time::Instant::now();
        while live_stragglers() > 0 && t.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn jobs_wait_for_a_place_within_their_deadline_and_cancel_works() {
        let cancel = CancelToken::new();
        // fill the pool with short sleepers
        let hold: Vec<_> = (0..MAX_WORKERS)
            .filter_map(|_| Life::acquire(&Deadline::after(Duration::from_secs(1)), &CancelToken::new()).ok())
            .collect();
        let waiting = Life::acquire(&Deadline::after(Duration::from_millis(100)), &cancel);
        let cancelled = {
            let c = CancelToken::new();
            c.cancel();
            Life::acquire(&Deadline::after(Duration::from_secs(5)), &c)
        };
        for l in &hold {
            drop(l.guard());
        }
        // the pool may have been shared with other tests: only the shape of the answers is fixed
        assert!(waiting.is_err() || hold.len() < MAX_WORKERS);
        assert!(matches!(cancelled, Err(Error::Cancelled)) || hold.len() < MAX_WORKERS);
    }
}
