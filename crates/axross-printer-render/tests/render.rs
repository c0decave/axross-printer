use axross_printer_core::job::{Orientation, Scaling};
use axross_printer_core::{CancelToken, Error};
use axross_printer_raster::{JobSpec, Page, PixelFormat};
use axross_printer_render::{Budget, Kind, RenderTarget, open_bytes, render_pages};
use axross_printer_testkit::sample_pdf;
use std::time::{Duration, Instant};

fn target(w: u32, h: u32, dpi: u32) -> RenderTarget {
    RenderTarget { width_px: w, height_px: h, dpi, scaling: Scaling::Fit, orientation: Orientation::Auto }
}

fn px(p: &Page, x: usize, y: usize) -> [u8; 3] {
    let i = (y * p.width as usize + x) * 3;
    [p.data[i], p.data[i + 1], p.data[i + 2]]
}

#[test]
fn pdf_pages_render_with_the_right_content() {
    let b = Budget::default();
    let doc = open_bytes(sample_pdf(2), (595, 842), &b).unwrap();
    assert_eq!(doc.kind, Kind::Pdf);
    assert_eq!(doc.pages, vec![(595.0, 842.0); 2]);
    let t = target(413, 585, 50);
    let pages = render_pages(&doc, &[0, 1], &t, &b).unwrap();
    assert_eq!(pages.len(), 2);
    let p = &pages[0];
    assert_eq!((p.width, p.height, p.format), (413, 585, PixelFormat::Rgb8));
    // the blue rectangle: x 72..372 pt, y 500..600 pt from the bottom
    let c = px(p, 154, 202);
    assert!(c[2] > 180 && c[0] < 90, "blue expected, got {c:?}");
    // the margin is white
    assert_eq!(px(p, 5, 5), [255, 255, 255]);
    // text made dark pixels
    let dark = p.data.as_chunks::<3>().0.iter().filter(|c| c[0] < 100 && c[1] < 100 && c[2] < 100).count();
    assert!(dark > 50, "text pixels: {dark}");
}

#[test]
fn landscape_pdf_turns_to_fit_portrait_paper() {
    // a landscape page: swap the MediaBox
    let pdf = String::from_utf8(sample_pdf(1)).unwrap().replace("[0 0 595 842]", "[0 0 842 595]");
    // (the xref offsets stay valid: same length)
    let b = Budget::default();
    let doc = open_bytes(pdf.into_bytes(), (595, 842), &b).unwrap();
    assert_eq!(doc.pages[0], (842.0, 595.0));
    let p = &render_pages(&doc, &[0], &target(413, 585, 50), &b).unwrap()[0];
    // rotated onto the portrait medium: the blue block (bottom-left of the landscape page)
    // ends up at the bottom-right of the paper
    let blue: Vec<(usize, usize)> = (0..585)
        .flat_map(|y| (0..413).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            let c = px(p, x, y);
            c[2] > 180 && c[0] < 90
        })
        .collect();
    assert!(blue.len() > 200, "blue pixels: {}", blue.len());
    let cx = blue.iter().map(|b| b.0).sum::<usize>() / blue.len();
    let cy = blue.iter().map(|b| b.1).sum::<usize>() / blue.len();
    assert!(cy > 585 / 2 && cx < 413 / 2, "centre {cx},{cy}");
}

#[test]
fn text_renders() {
    let b = Budget::default();
    let doc = open_bytes(b"Hello printer\nsecond line\n".to_vec(), (595, 842), &b).unwrap();
    assert_eq!(doc.kind, Kind::Text);
    let p = &render_pages(&doc, &[0], &target(595, 842, 72), &b).unwrap()[0];
    let dark = p.data.as_chunks::<3>().0.iter().filter(|c| c[0] < 128).count();
    assert!(dark > 100);
    // the text starts near the top-left margin
    let first_dark_row = (0..842).find(|&y| (0..595).any(|x| px(p, x, y)[0] < 128)).unwrap();
    assert!((45..75).contains(&first_dark_row), "first text row {first_dark_row}");
}

#[test]
fn images_render_fitted() {
    let mut rgb = image::RgbImage::new(200, 100);
    for (x, _y, p) in rgb.enumerate_pixels_mut() {
        *p = if x < 100 { image::Rgb([255, 0, 0]) } else { image::Rgb([0, 0, 255]) };
    }
    for fmt in [image::ImageFormat::Png, image::ImageFormat::Jpeg] {
        let mut bytes = Vec::new();
        rgb.write_to(&mut std::io::Cursor::new(&mut bytes), fmt).unwrap();
        let b = Budget::default();
        let doc = open_bytes(bytes, (595, 842), &b).unwrap();
        // a 2:1 image on a portrait medium turns (auto rotation) and fills the width
        let p = &render_pages(&doc, &[0], &target(400, 600, 72), &b).unwrap()[0];
        let nonwhite: usize = p.data.as_chunks::<3>().0.iter().filter(|c| c[0] < 250 || c[1] < 250).count();
        assert!(nonwhite > 400 * 300, "{fmt:?}: {nonwhite}");
    }
}

#[test]
fn png_with_alpha_goes_over_white() {
    let mut img = image::RgbaImage::new(10, 10);
    for p in img.pixels_mut() {
        *p = image::Rgba([0, 0, 0, 0]);
    }
    let mut bytes = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png).unwrap();
    let b = Budget::default();
    let doc = open_bytes(bytes, (595, 842), &b).unwrap();
    let p = &render_pages(&doc, &[0], &target(100, 100, 72), &b).unwrap()[0];
    assert!(p.data.iter().all(|v| *v == 255));
}

#[test]
fn budgets_hold() {
    let doc = open_bytes(sample_pdf(1), (595, 842), &Budget::default()).unwrap();
    // too many pixels
    let b = Budget { max_pixels: 1000, ..Default::default() };
    let e = render_pages(&doc, &[0], &target(100, 100, 72), &b).unwrap_err();
    assert!(matches!(e, Error::Conversion(_)), "{e:?}");
    // no time at all
    let b = Budget { time: Duration::ZERO, ..Default::default() };
    assert!(matches!(render_pages(&doc, &[0], &target(100, 100, 72), &b).unwrap_err(), Error::Timeout(_)));
    // cancelled
    let c = CancelToken::new();
    c.cancel();
    let b = Budget { cancel: c, ..Default::default() };
    assert_eq!(render_pages(&doc, &[0], &target(100, 100, 72), &b).unwrap_err(), Error::Cancelled);
    // a page that does not exist
    assert!(render_pages(&doc, &[5], &target(100, 100, 72), &Budget::default()).is_err());
}

#[test]
fn garbage_and_hostile_files_are_errors_and_quick() {
    let b = Budget { time: Duration::from_secs(20), ..Default::default() };
    for bad in [&b"%PDF-1.4\ngarbage"[..], b"\xff\xd8\xff\xe0 not a jpeg", &[0u8, 1, 2, 3, 4, 5][..], b""] {
        let t = Instant::now();
        assert!(open_bytes(bad.to_vec(), (595, 842), &b).is_err());
        assert!(t.elapsed() < Duration::from_secs(5));
    }
    // mutations of a good PDF: never a panic of ours, always within the budget
    let good = sample_pdf(2);
    let mut seed = 99u32;
    let mut rnd = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    let start = Instant::now();
    for _ in 0..150 {
        let mut m = good.clone();
        for _ in 0..3 {
            let i = rnd() as usize % m.len();
            m[i] = rnd() as u8;
        }
        if let Ok(d) = open_bytes(m, (595, 842), &b) {
            let _ = render_pages(&d, &[0], &target(100, 140, 12), &b);
        }
    }
    assert!(start.elapsed() < Duration::from_secs(120), "{:?}", start.elapsed());
}

#[test]
fn pclm_written_by_us_renders_back_the_same() {
    // a smooth gradient page at 72 dpi: PCLm (JPEG strips) -> hayro -> compare
    let (w, h) = (200u32, 120u32);
    let mut data = Vec::new();
    for y in 0..h {
        for x in 0..w {
            data.extend_from_slice(&[(x * 255 / w) as u8, (y * 255 / h) as u8, 128]);
        }
    }
    let page = Page::new(w, h, PixelFormat::Rgb8, data).unwrap();
    let job = JobSpec::new(72, (w, h), "custom_x_200x120");
    let mut pdf = Vec::new();
    axross_printer_raster::pclm::write_pclm(
        &mut pdf,
        &job,
        axross_printer_raster::ok_pages(std::slice::from_ref(&page)),
        &Default::default(),
    )
    .unwrap();
    let b = Budget::default();
    // a PCLm file is a PDF file: `%PDF-1.7`, then the line `%PCLm 1.0`
    assert!(pdf.starts_with(b"%PDF-1.7\n%PCLm 1.0\n"));
    let doc = open_bytes(pdf.clone(), (w, h), &b).unwrap();
    assert_eq!(doc.pages.len(), 1);
    let out = &render_pages(&doc, &[0], &target(w, h, 72), &b).unwrap()[0];
    let mut err = 0u64;
    for (a, b) in page.data.iter().zip(&out.data) {
        err += (*a as i32 - *b as i32).unsigned_abs() as u64;
    }
    let mean = err as f64 / page.data.len() as f64;
    assert!(mean < 8.0, "mean error {mean}");
}

#[test]
fn image_wrapped_into_a_pdf_renders_back() {
    let mut rgb = image::RgbImage::new(300, 200);
    for (x, _y, p) in rgb.enumerate_pixels_mut() {
        *p = if x < 150 { image::Rgb([255, 0, 0]) } else { image::Rgb([0, 0, 255]) };
    }
    let mut bytes = Vec::new();
    rgb.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png).unwrap();
    let b = Budget::default();
    let doc = open_bytes(bytes, (595, 842), &b).unwrap();
    let pdf = axross_printer_render::wrap::image_to_pdf(&doc, (595, 842), Scaling::Fit, Orientation::Auto, &b).unwrap();
    let d2 = open_bytes(pdf, (595, 842), &b).unwrap();
    assert_eq!(d2.kind, Kind::Pdf);
    assert_eq!(d2.pages, vec![(595.0, 842.0)]);
    let p = &render_pages(&d2, &[0], &target(298, 421, 36), &b).unwrap()[0];
    let red = p.data.as_chunks::<3>().0.iter().filter(|c| c[0] > 200 && c[1] < 60).count();
    let blue = p.data.as_chunks::<3>().0.iter().filter(|c| c[2] > 200 && c[0] < 60).count();
    assert!(red > 5000 && blue > 5000, "{red} {blue}");
}

/// `page_stream`, retried while other tests of this binary hold every worker.
fn stream_when_free(
    doc: &axross_printer_render::Document,
    idx: &[usize],
    t: &RenderTarget,
    b: &Budget,
) -> axross_printer_render::PageStream {
    for _ in 0..100 {
        match axross_printer_render::page_stream(doc, idx, t, b) {
            Ok(s) => return s,
            Err(Error::Timeout(_)) => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => panic!("{e:?}"),
        }
    }
    panic!("no render worker became free");
}

#[test]
fn a_streamed_render_has_one_deadline_a_page_deadline_and_a_page_cap() {
    axross_printer_core::use_english_for_tests();
    use axross_printer_render::page_stream;
    let doc = open_bytes(sample_pdf(12), (595, 842), &Budget::default()).unwrap();
    let idx: Vec<usize> = (0..12).collect();
    let t = target(100, 140, 12);
    // all pages come out in order from one worker
    let got: Vec<_> = page_stream(&doc, &idx, &t, &Budget::default()).unwrap().collect();
    assert_eq!(got.len(), 12);
    assert!(got.iter().all(|p| p.is_ok()));
    // the page cap of the whole job
    let b = Budget { max_pages: 5, ..Default::default() };
    let e = page_stream(&doc, &idx, &t, &b).err().unwrap();
    assert!(matches!(e, Error::Conversion(ref m) if m.contains("12 pages selected")), "{e:?}");
    // one total deadline
    let b = Budget { time: Duration::ZERO, ..Default::default() };
    let first = stream_when_free(&doc, &idx, &t, &b).next().unwrap();
    assert!(matches!(first, Err(Error::Timeout(_))), "{first:?}");
    // and a deadline for each page
    let b = Budget { page_time: Duration::ZERO, ..Default::default() };
    let first = stream_when_free(&doc, &idx, &t, &b).next().unwrap();
    assert!(matches!(first, Err(Error::Timeout(ref m)) if m.contains("one page")), "{first:?}");
    // dropping a stream early lets the worker end by itself
    {
        let mut s = page_stream(&doc, &idx, &t, &Budget::default()).unwrap();
        let _ = s.next();
    }
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(axross_printer_render::live_stragglers(), 0);
}

/// One page with a single `w` x `h` RGB Flate image whose data is a few KiB.
fn pdf_with_image(w: i32, h: i32) -> Vec<u8> {
    use pdf_writer::{Finish, Name, Pdf, Rect, Ref};
    use std::io::Write;
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    z.write_all(&vec![0u8; 3 * 64 * 64]).unwrap();
    let data = z.finish().unwrap();
    let mut b = Pdf::new();
    let (cat, tree, page, content, img) = (Ref::new(1), Ref::new(2), Ref::new(3), Ref::new(4), Ref::new(5));
    b.catalog(cat).pages(tree);
    b.pages(tree).kids([page]).count(1);
    let mut p = b.page(page);
    p.parent(tree).media_box(Rect::new(0.0, 0.0, 200.0, 200.0)).contents(content);
    p.resources().x_objects().pair(Name(b"Im"), img);
    p.finish();
    b.stream(content, b"q 200 0 0 200 0 0 cm /Im Do Q");
    let mut im = b.image_xobject(img, &data);
    im.filter(pdf_writer::Filter::FlateDecode);
    im.width(w).height(h);
    im.color_space().device_rgb();
    im.bits_per_component(8);
    im.finish();
    b.finish()
}

#[test]
fn a_pdf_with_a_huge_image_is_refused_before_anything_is_decoded() {
    axross_printer_core::use_english_for_tests();
    // 30000 x 30000 RGB would be 4 GiB of RGBA; the file is a few KiB
    let pdf = pdf_with_image(30000, 30000);
    assert!(pdf.len() < 10_000);
    for b in [Budget::default(), Budget::preview(Duration::from_secs(8), CancelToken::new())] {
        let t = Instant::now();
        let e = open_bytes(pdf.clone(), (595, 842), &b).err().expect("refused");
        assert!(matches!(&e, Error::Conversion(m) if m.contains("30000 x 30000")), "{e:?}");
        assert!(t.elapsed() < Duration::from_secs(5));
    }
    // the preview's budget is much smaller than a print job's: 8000 x 8000 passes one, not the other
    let mid = pdf_with_image(8000, 8000);
    assert!(open_bytes(mid.clone(), (595, 842), &Budget::default()).is_ok());
    assert!(open_bytes(mid, (595, 842), &Budget::preview(Duration::from_secs(8), CancelToken::new())).is_err());
    // an ordinary image page still opens and renders under the preview budget
    let ok = pdf_with_image(64, 64);
    let b = Budget::preview(Duration::from_secs(8), CancelToken::new());
    let doc = open_bytes(ok, (595, 842), &b).unwrap();
    assert_eq!(doc.pages.len(), 1);
}
