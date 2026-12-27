//! What the user asks of one print job.

use crate::error::{Error, Result};
use crate::lang::Language;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Duplex {
    #[default]
    Off,
    /// Flip on the long edge (portrait books).
    Long,
    /// Flip on the short edge (calendars, landscape).
    Short,
}

impl Duplex {
    pub fn parse(s: &str) -> Result<Duplex> {
        Ok(match s.to_ascii_lowercase().as_str() {
            "off" | "none" | "simplex" | "one-sided" => Duplex::Off,
            "long" | "long-edge" | "duplex" | "on" | "two-sided-long-edge" => Duplex::Long,
            "short" | "short-edge" | "tumble" | "two-sided-short-edge" => Duplex::Short,
            o => return Err(Error::Usage(format!("--duplex: long, short or off, not {o:?}"))),
        })
    }
    /// The IPP `sides` keyword.
    pub fn ipp(self) -> &'static str {
        match self {
            Duplex::Off => "one-sided",
            Duplex::Long => "two-sided-long-edge",
            Duplex::Short => "two-sided-short-edge",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Color {
    #[default]
    Auto,
    Color,
    Gray,
    /// Black and white, no grey (bilevel).
    Mono,
}

impl Color {
    pub fn ipp(self) -> Option<&'static str> {
        match self {
            Color::Auto => None,
            Color::Color => Some("color"),
            Color::Gray => Some("monochrome"),
            Color::Mono => Some("bi-level"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Quality {
    Draft,
    #[default]
    Normal,
    High,
}

impl Quality {
    pub fn parse(s: &str) -> Result<Quality> {
        Ok(match s.to_ascii_lowercase().as_str() {
            "draft" => Quality::Draft,
            "normal" => Quality::Normal,
            "high" => Quality::High,
            o => return Err(Error::Usage(format!("--quality: draft, normal or high, not {o:?}"))),
        })
    }
    pub fn ipp(self) -> i32 {
        match self {
            Quality::Draft => 3,
            Quality::Normal => 4,
            Quality::High => 5,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Orientation {
    #[default]
    Auto,
    Portrait,
    Landscape,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Scaling {
    #[default]
    Fit,
    Fill,
    None,
}

impl Scaling {
    pub fn parse(s: &str) -> Result<Scaling> {
        Ok(match s.to_ascii_lowercase().as_str() {
            "fit" => Scaling::Fit,
            "fill" => Scaling::Fill,
            "none" => Scaling::None,
            o => return Err(Error::Usage(format!("--scale: fit, fill or none, not {o:?}"))),
        })
    }
    pub fn ipp(self) -> &'static str {
        match self {
            Scaling::Fit => "fit",
            Scaling::Fill => "fill",
            Scaling::None => "none",
        }
    }
}

/// `1-3,7,10-` as a sorted list of 1-based inclusive ranges (the end `u32::MAX`
/// means "to the last page").
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PageRanges(pub Vec<(u32, u32)>);

impl PageRanges {
    pub fn parse(s: &str) -> Result<PageRanges> {
        let mut v = Vec::new();
        for part in s.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            let bad = || Error::Usage(format!("bad page range {part:?} (like 1-3,7,10-)"));
            let (a, b) = match part.split_once('-') {
                Some((a, "")) => (a.parse::<u32>().map_err(|_| bad())?, u32::MAX),
                Some(("", b)) => (1, b.parse::<u32>().map_err(|_| bad())?),
                Some((a, b)) => (a.parse::<u32>().map_err(|_| bad())?, b.parse::<u32>().map_err(|_| bad())?),
                None => {
                    let n = part.parse::<u32>().map_err(|_| bad())?;
                    (n, n)
                }
            };
            if a == 0 || b < a {
                return Err(bad());
            }
            v.push((a, b));
        }
        if v.is_empty() {
            return Err(Error::Usage("empty page range".into()));
        }
        if v.len() > 64 {
            return Err(Error::Usage("too many page ranges".into()));
        }
        v.sort();
        // merge
        let mut out: Vec<(u32, u32)> = Vec::new();
        for (a, b) in v {
            match out.last_mut() {
                Some(l) if a <= l.1.saturating_add(1) => l.1 = l.1.max(b),
                _ => out.push((a, b)),
            }
        }
        Ok(PageRanges(out))
    }

    pub fn contains(&self, page: u32) -> bool {
        self.0.is_empty() || self.0.iter().any(|&(a, b)| page >= a && page <= b)
    }

    /// The selected pages out of `total`, in order.
    pub fn pages(&self, total: u32) -> Vec<u32> {
        (1..=total).filter(|p| self.contains(*p)).collect()
    }

    pub fn is_all(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::fmt::Display for PageRanges {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let parts: Vec<String> = self
            .0
            .iter()
            .map(|&(a, b)| match (a == b, b == u32::MAX) {
                (true, _) => a.to_string(),
                (_, true) => format!("{a}-"),
                _ => format!("{a}-{b}"),
            })
            .collect();
        f.write_str(&parts.join(","))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JobOptions {
    pub copies: u32,
    pub duplex: Duplex,
    /// PWG media name (`iso_a4_210x297mm`) or a short alias (`a4`, `letter`).
    pub media: Option<String>,
    pub color: Color,
    pub quality: Quality,
    pub orientation: Orientation,
    pub scaling: Scaling,
    pub ranges: PageRanges,
    pub title: Option<String>,
    /// Hide the file name: the job is called `Untitled`.
    pub hide_name: bool,
    /// Force an output language (`--format`).
    pub format: Option<Language>,
    /// Force a resolution in dpi (square).
    pub dpi: Option<u32>,
    /// Send the file's bytes as they are: no rendering, no conversion, no
    /// wrapping (CLI `--as-is`). Options that would need rendering are ignored
    /// with a warning.
    pub as_is: bool,
    /// Send as it is whenever the printer takes the file's format (the
    /// setting "always send files as they are when possible"); otherwise the
    /// file is converted as usual.
    pub as_is_when_possible: bool,
    /// With `as_is` to a raw, LPD or USB printer: wrap the bytes in the PJL
    /// envelope (UEL, `@PJL JOB`, `EOJ`) and let it carry copies, duplex and
    /// paper. Off: the bytes only.
    pub pjl_wrap: bool,
}

impl Default for JobOptions {
    fn default() -> Self {
        JobOptions {
            copies: 1,
            duplex: Duplex::Off,
            media: None,
            color: Color::Auto,
            quality: Quality::Normal,
            orientation: Orientation::Auto,
            scaling: Scaling::Fit,
            ranges: PageRanges::default(),
            title: None,
            hide_name: false,
            format: None,
            dpi: None,
            as_is: false,
            as_is_when_possible: false,
            pjl_wrap: false,
        }
    }
}

impl JobOptions {
    pub fn validate(&self) -> Result<()> {
        if self.copies == 0 || self.copies > 999 {
            return Err(Error::Usage("--copies: 1 to 999".into()));
        }
        if let Some(d) = self.dpi
            && !(72..=1200).contains(&d)
        {
            return Err(Error::Usage("--dpi: 72 to 1200".into()));
        }
        if let Some(m) = &self.media {
            MediaSize::resolve(m)?;
        }
        Ok(())
    }
}

/// A paper size in hundredths of a millimetre, with its PWG name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaSize {
    pub name: String,
    /// Width and height in 1/100 mm (portrait: width <= height for the usual sizes).
    pub w: u32,
    pub h: u32,
}

impl MediaSize {
    /// Short aliases and PWG self-describing names (`<class>_<name>_<w>x<h><mm|in>`).
    pub fn resolve(s: &str) -> Result<MediaSize> {
        let alias = match s.to_ascii_lowercase().as_str() {
            "a3" => "iso_a3_297x420mm",
            "a4" => "iso_a4_210x297mm",
            "a5" => "iso_a5_148x210mm",
            "a6" => "iso_a6_105x148mm",
            "b5" => "iso_b5_176x250mm",
            "letter" => "na_letter_8.5x11in",
            "legal" => "na_legal_8.5x14in",
            "tabloid" | "ledger" => "na_ledger_11x17in",
            "executive" => "na_executive_7.25x10.5in",
            "4x6" => "na_index-4x6_4x6in",
            "5x7" => "na_5x7_5x7in",
            _ => s,
        };
        Self::from_pwg(alias)
            .ok_or_else(|| Error::Usage(format!("unknown paper size {s:?} (a4, letter, ... or iso_a4_210x297mm)")))
    }

    pub fn from_pwg(name: &str) -> Option<MediaSize> {
        let last = name.rsplit('_').next()?;
        let (dims, unit) = if let Some(d) = last.strip_suffix("mm") {
            (d, 100.0)
        } else {
            let d = last.strip_suffix("in")?;
            (d, 2540.0)
        };
        let (w, h) = dims.split_once('x')?;
        let (w, h): (f64, f64) = (w.parse().ok()?, h.parse().ok()?);
        if !(w > 0.0 && h > 0.0 && w < 5000.0 && h < 5000.0) {
            return None;
        }
        Some(MediaSize { name: name.to_string(), w: (w * unit).round() as u32, h: (h * unit).round() as u32 })
    }

    /// Pixels at `dpi` (width, height).
    pub fn pixels(&self, dpi: u32) -> (u32, u32) {
        let f = |v: u32| ((v as f64) / 2540.0 * dpi as f64).round() as u32;
        (f(self.w), f(self.h))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        let r = PageRanges::parse("3,1-2,7,10-").unwrap();
        assert_eq!(r.0, vec![(1, 3), (7, 7), (10, u32::MAX)]);
        assert_eq!(r.pages(12), vec![1, 2, 3, 7, 10, 11, 12]);
        assert_eq!(r.to_string(), "1-3,7,10-");
        assert!(PageRanges::parse("0").is_err());
        assert!(PageRanges::parse("5-3").is_err());
        assert!(PageRanges::parse("a").is_err());
        assert!(PageRanges::default().contains(99));
    }

    #[test]
    fn media() {
        let a4 = MediaSize::resolve("a4").unwrap();
        assert_eq!((a4.w, a4.h), (21000, 29700));
        assert_eq!(a4.pixels(300), (2480, 3508));
        let l = MediaSize::resolve("letter").unwrap();
        assert_eq!(l.pixels(300), (2550, 3300));
        assert!(MediaSize::resolve("nonsense").is_err());
    }

    #[test]
    fn options() {
        assert!(JobOptions { copies: 0, ..Default::default() }.validate().is_err());
        assert!(JobOptions::default().validate().is_ok());
        assert_eq!(Duplex::parse("long").unwrap().ipp(), "two-sided-long-edge");
    }
}
