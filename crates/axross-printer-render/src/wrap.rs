//! Image to PDF: one page of the medium's size with the image placed on it
//! (fit, fill or actual size, auto-rotated) as a Flate-compressed RGB image
//! XObject, downscaled to at most 300 dpi of the medium. Used when the
//! printer takes PDF but the user prints a picture.

use crate::doc::{Budget, Document};
use crate::layout;
use crate::sniff::Kind;
use axross_printer_core::job::{Orientation, Scaling};
use axross_printer_core::{Error, Result};
use pdf_writer::{Content, Filter, Finish, Name, Pdf, Rect, Ref};
use std::io::Write;

pub fn image_to_pdf(
    doc: &Document,
    media_pt: (u32, u32),
    scaling: Scaling,
    orientation: Orientation,
    budget: &Budget,
) -> Result<Vec<u8>> {
    if !matches!(doc.kind, Kind::Jpeg | Kind::Png) {
        return Err(Error::Conversion(t!("err.render.not_image")));
    }
    let bytes = doc.bytes.clone();
    let mp = budget.max_pixels;
    crate::doc::run_budgeted_pub(budget, "preparing the image", move || {
        let img = crate::doc::image_decode_pub(&bytes, mp)?;
        let (w, h) = (img.width(), img.height());
        let nat = (w as f32 * 0.75, h as f32 * 0.75);
        // the medium in points: 1 point = 1 pixel for the layout
        let pl = layout::place(nat, media_pt, 72, scaling, orientation);
        // keep at most 300 dpi of the placed size
        let placed_in_w = pl.w as f64 / 72.0;
        let max_w = ((placed_in_w * 300.0) as u32).max(1);
        let (rw, rh) = if pl.rotate { (h, w) } else { (w, h) };
        let (img, rw, rh) = if rw > max_w {
            let nh = ((rh as f64) * (max_w as f64 / rw as f64)).round().max(1.0) as u32;
            (
                image::imageops::resize(
                    &img,
                    if pl.rotate { nh } else { max_w },
                    if pl.rotate { max_w } else { nh },
                    image::imageops::FilterType::Triangle,
                ),
                max_w,
                nh,
            )
        } else {
            (img, rw, rh)
        };
        let img = if pl.rotate { image::imageops::rotate270(&img) } else { img };
        let _ = (rw, rh);
        let (iw, ih) = (img.width(), img.height());
        let raw = img.into_raw();
        let z = flate2_like(&raw);
        let mut pdf = Pdf::new();
        let (catalog, tree, page, content, image_ref) =
            (Ref::new(1), Ref::new(2), Ref::new(3), Ref::new(4), Ref::new(5));
        pdf.catalog(catalog).pages(tree);
        pdf.pages(tree).kids([page]).count(1);
        let mut c = Content::new();
        c.save_state();
        // pdf-writer's origin is bottom-left
        let (dx, dy) = (pl.x as f32, media_pt.1 as f32 - pl.y as f32 - pl.h as f32);
        c.transform([pl.w as f32, 0.0, 0.0, pl.h as f32, dx, dy]);
        c.x_object(Name(b"Im0"));
        c.restore_state();
        pdf.stream(content, &c.finish());
        let mut p = pdf.page(page);
        p.parent(tree);
        p.media_box(Rect::new(0.0, 0.0, media_pt.0 as f32, media_pt.1 as f32));
        p.contents(content);
        p.resources().x_objects().pair(Name(b"Im0"), image_ref);
        p.finish();
        let mut im = pdf.image_xobject(image_ref, &z);
        im.filter(Filter::FlateDecode);
        im.width(iw as i32);
        im.height(ih as i32);
        im.color_space().device_rgb();
        im.bits_per_component(8);
        im.finish();
        Ok(pdf.finish())
    })
}

fn flate2_like(data: &[u8]) -> Vec<u8> {
    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    let mut e = ZlibEncoder::new(Vec::new(), Compression::new(6));
    e.write_all(data).expect("vec write");
    e.finish().expect("vec write")
}
