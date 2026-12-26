//! Opening and rendering documents. Every operation that touches an
//! untrusted file runs on a worker thread with a deadline; when the deadline
//! passes the caller gets an error at once (the worker is abandoned and ends
//! when it ends: hayro cannot be interrupted).

use crate::layout::{self, Placement};
use crate::sniff::{Kind, sniff};
use axross_printer_core::job::{Orientation, Scaling};
use axross_printer_core::{CancelToken, Deadline, Error, Result};
use axross_printer_raster::{Page, PixelFormat};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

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
    pub cancel: CancelToken,
}

impl Default for Budget {
    fn default() -> Self {
        Budget {
            time: Duration::from_secs(120),
            max_pixels: 140_000_000,
            max_input_bytes: 512 << 20,
            cancel: CancelToken::new(),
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

/// Run `f` on a worker thread and wait for it, at most until the deadline,
/// checking the cancel token every 50 ms.
fn run_budgeted<T: Send + 'static>(
    budget: &Budget,
    what: &str,
    f: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name(format!("render-{what}"))
        .stack_size(64 << 20)
        .spawn(move || {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
            let _ =
                tx.send(r.unwrap_or_else(|_| Err(Error::Conversion("the renderer crashed on this document".into()))));
        })
        .map_err(|e| Error::Local(e.to_string()))?;
    let deadline = Deadline::after(budget.time);
    loop {
        if budget.cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        if deadline.expired() {
            return Err(Error::Timeout(format!("{what} took longer than {} s", budget.time.as_secs())));
        }
        match rx.recv_timeout(deadline.slice(Duration::from_millis(50))) {
            Ok(r) => return r,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(Error::Conversion("the renderer stopped".into())),
        }
    }
}

fn pdf_page_sizes(bytes: &Arc<Vec<u8>>) -> Result<Vec<(f32, f32)>> {
    use hayro::hayro_syntax::Pdf;
    let pdf = Pdf::new(bytes.clone()).map_err(|e| Error::Conversion(format!("cannot read the PDF: {e:?}")))?;
    let pages = pdf.pages();
    if pages.is_empty() {
        return Err(Error::Conversion("the PDF has no pages".into()));
    }
    if pages.len() > 20_000 {
        return Err(Error::Conversion("the PDF has too many pages".into()));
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
    let mut dec = reader.into_decoder().map_err(|e| Error::Conversion(format!("cannot read the image: {e}")))?;
    let orient = dec.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let (w, h) = dec.dimensions();
    if (w as u64) * (h as u64) > max_pixels {
        return Err(Error::Conversion("the image is too large".into()));
    }
    let mut img = image::DynamicImage::from_decoder(dec)
        .map_err(|e| Error::Conversion(format!("cannot decode the image: {e}")))?;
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
        return Err(Error::Conversion("the file is too large".into()));
    }
    let kind = sniff(&bytes);
    let bytes = Arc::new(bytes);
    match kind {
        Kind::Pdf => {
            let b = bytes.clone();
            let pages = run_budgeted(budget, "opening the PDF", move || pdf_page_sizes(&b))?;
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
                let (w, h) =
                    img.into_dimensions().map_err(|e| Error::Conversion(format!("cannot read the image: {e}")))?;
                if (w as u64) * (h as u64) > max {
                    return Err(Error::Conversion("the image is too large".into()));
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
            let pages = run_budgeted(budget, "laying out the text", move || pdf_page_sizes(&b))?;
            Ok(Document { kind, bytes, pages, pdf: Some(pdf) })
        }
        k if k.is_printer_language() => Ok(Document { kind: k, bytes, pages: Vec::new(), pdf: None }),
        _ => Err(Error::Conversion(
            "this file type is not supported (PDF, JPEG, PNG, plain text, or ready printer data)".into(),
        )),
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
        return Err(Error::Conversion(format!(
            "a {}x{} pixel page is too large for the memory budget: use a lower resolution",
            t.width_px, t.height_px
        )));
    }
    Ok(())
}

fn render_pdf_pages(
    bytes: Arc<Vec<u8>>,
    indexes: Vec<usize>,
    t: RenderTarget,
    max_pixels: u64,
    cancel: CancelToken,
) -> Result<Vec<Page>> {
    use hayro::hayro_interpret::InterpreterSettings;
    use hayro::hayro_syntax::Pdf;
    use hayro::vello_cpu::color::palette::css::WHITE;
    use hayro::{PixmapSettings, RenderCache, RenderSettings};
    let pdf = Pdf::new(bytes).map_err(|e| Error::Conversion(format!("cannot read the PDF: {e:?}")))?;
    let pages = pdf.pages();
    let cache = RenderCache::new();
    let settings = InterpreterSettings::default();
    let mut out = Vec::new();
    for i in indexes {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let page = pages.get(i).ok_or_else(|| Error::Conversion(format!("page {} does not exist", i + 1)))?;
        let nat = page.render_dimensions();
        let pl = layout::place(nat, (t.width_px, t.height_px), t.dpi, t.scaling, t.orientation);
        // hayro renders the unrotated page at `scale`
        let (rw, rh) = if pl.rotate { (pl.h, pl.w) } else { (pl.w, pl.h) };
        if (rw as u64) * (rh as u64) > max_pixels || rw > 65_000 || rh > 65_000 {
            return Err(Error::Conversion("the page is too large at this resolution".into()));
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
        out.push(composite(pix.data_as_u8_slice(), pw, ph, true, &pl, &t));
    }
    Ok(out)
}

/// Render the given pages (0-based) of the document.
pub fn render_pages(doc: &Document, indexes: &[usize], target: &RenderTarget, budget: &Budget) -> Result<Vec<Page>> {
    check_target(target, budget)?;
    if indexes.len() > 20_000 {
        return Err(Error::Conversion("too many pages".into()));
    }
    let t = *target;
    match doc.kind {
        Kind::Pdf | Kind::Text => {
            let bytes = doc.pdf.clone().unwrap_or_else(|| doc.bytes.clone());
            let idx = indexes.to_vec();
            let (mp, c) = (budget.max_pixels, budget.cancel.clone());
            run_budgeted(budget, "rendering the page", move || render_pdf_pages(bytes, idx, t, mp, c))
        }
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
                    return Err(Error::Conversion("the page is too large at this resolution".into()));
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
        _ => Err(Error::Conversion("ready printer data is not rendered".into())),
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
