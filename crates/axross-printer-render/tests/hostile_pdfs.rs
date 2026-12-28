//! Hostile PDFs (review 4, F2): huge images hidden where a raw scan does not look (a Flate content
//! stream, indirect dimensions, a JPEG header, a soft mask, an image mask), a stream that inflates
//! twice, a form that includes itself. Each is refused at open or drawn within the budget: never a
//! panic, never an allocation of the size the file claims, never a hang.

use axross_printer_core::job::{Orientation, Scaling};
use axross_printer_render::{Budget, RenderTarget, open_bytes, render_pages};
use std::time::{Duration, Instant};

#[test]
fn hostile_pdfs_are_refused_or_drawn_within_the_budget() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/hostile-pdfs");
    let mut names: Vec<_> =
        std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    assert!(names.len() >= 9, "the files are there: {names:?}");
    for n in names {
        let bytes = std::fs::read(dir.join(&n)).unwrap();
        let t = Instant::now();
        let budget = Budget::default();
        if let Ok(doc) = open_bytes(bytes, (595, 842), &budget) {
            let target = RenderTarget {
                width_px: 400,
                height_px: 400,
                dpi: 72,
                scaling: Scaling::Fit,
                orientation: Orientation::Auto,
            };
            // (Ok or Err are both fine: the point is that it ends, and without an allocation of the claimed size; the
            // bound is far above what a loaded machine needs and far below a hang)
            let _ = render_pages(&doc, &[0], &target, &budget);
        }
        assert!(t.elapsed() < Duration::from_secs(90), "{n} took {:?}", t.elapsed());
    }
}
