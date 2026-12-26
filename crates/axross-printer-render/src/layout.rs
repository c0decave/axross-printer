//! Placing a page of a given natural size onto the medium: fit, fill or
//! actual size, with automatic rotation.

use axross_printer_core::job::{Orientation, Scaling};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    /// Rotate the page 90 degrees counter-clockwise before placing it.
    pub rotate: bool,
    /// Scale applied to the page's natural size in points (pixels per point).
    pub scale: f64,
    /// Where the (rotated, scaled) page's top-left lands on the medium, in
    /// pixels; may be negative (a cropped fill).
    pub x: i64,
    pub y: i64,
    /// Size of the drawn page in pixels.
    pub w: u32,
    pub h: u32,
}

/// `nat`: the page's natural size in points; `medium`: the medium in pixels.
pub fn place(nat: (f32, f32), medium: (u32, u32), dpi: u32, scaling: Scaling, orientation: Orientation) -> Placement {
    let (nw, nh) = (nat.0.max(1.0) as f64, nat.1.max(1.0) as f64);
    let (mw, mh) = (medium.0 as f64, medium.1 as f64);
    let rotate = match orientation {
        Orientation::Auto => {
            scaling != Scaling::None && (nw > nh) != (mw > mh) && (nw - nh).abs() > 1.0 && (mw - mh).abs() > 1.0
        }
        Orientation::Portrait => false,
        Orientation::Landscape => true,
    };
    let (pw, ph) = if rotate { (nh, nw) } else { (nw, nh) };
    let scale = match scaling {
        Scaling::Fit => (mw / pw).min(mh / ph),
        Scaling::Fill => (mw / pw).max(mh / ph),
        Scaling::None => dpi as f64 / 72.0,
    };
    let (w, h) = (((pw * scale).round() as u32).max(1), ((ph * scale).round() as u32).max(1));
    // centred
    let x = (mw as i64 - w as i64) / 2;
    let y = (mh as i64 - h as i64) / 2;
    Placement { rotate, scale, x, y, w, h }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a4_on_a4_fills_exactly() {
        let p = place((595.0, 842.0), (2480, 3508), 300, Scaling::Fit, Orientation::Auto);
        assert!(!p.rotate);
        assert!((p.w as i64 - 2480).abs() <= 2 && (p.h as i64 - 3508).abs() <= 2);
        assert!(p.x.abs() <= 2 && p.y.abs() <= 2);
    }

    #[test]
    fn landscape_page_turns_on_portrait_paper() {
        let p = place((842.0, 595.0), (2480, 3508), 300, Scaling::Fit, Orientation::Auto);
        assert!(p.rotate);
        assert!(p.w <= 2480 && p.h <= 3508);
        let p = place((842.0, 595.0), (2480, 3508), 300, Scaling::Fit, Orientation::Portrait);
        assert!(!p.rotate);
        assert!(p.w <= 2480 && p.h < 2000 && p.y > 0);
    }

    #[test]
    fn fill_crops_and_none_keeps_size() {
        let p = place((300.0, 300.0), (1000, 2000), 100, Scaling::Fill, Orientation::Auto);
        assert!(p.h >= 2000 && p.w >= 1000 && p.x < 0);
        let p = place((72.0, 72.0), (1000, 1000), 300, Scaling::None, Orientation::Auto);
        assert_eq!((p.w, p.h), (300, 300));
        assert_eq!((p.x, p.y), (350, 350));
    }
}
