//! What a file is, from its first bytes. Never from the extension alone.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Pdf,
    Jpeg,
    Png,
    PwgRaster,
    Urf,
    PclXl,
    Pcl,
    PostScript,
    Text,
    Unknown,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Pdf => "PDF",
            Kind::Jpeg => "JPEG",
            Kind::Png => "PNG",
            Kind::PwgRaster => "PWG Raster",
            Kind::Urf => "Apple Raster (URF)",
            Kind::PclXl => "PCL XL",
            Kind::Pcl => "PCL",
            Kind::PostScript => "PostScript",
            Kind::Text => "plain text",
            Kind::Unknown => "unknown",
        }
    }

    /// Ready-made printer data (sent as is when the printer speaks it).
    pub fn is_printer_language(self) -> bool {
        matches!(self, Kind::PwgRaster | Kind::Urf | Kind::PclXl | Kind::Pcl | Kind::PostScript)
    }
}

const UEL: &[u8] = b"\x1b%-12345X";

/// Skip a leading UEL and `@PJL` lines to see the language that follows.
pub fn skip_pjl(b: &[u8]) -> &[u8] {
    let mut b = b;
    for _ in 0..200 {
        if let Some(r) = b.strip_prefix(UEL) {
            b = r;
        } else if b.starts_with(b"@PJL") {
            match b.iter().position(|&c| c == b'\n') {
                Some(i) => b = &b[i + 1..],
                None => return &b[b.len()..],
            }
        } else {
            break;
        }
    }
    b
}

pub fn sniff(head: &[u8]) -> Kind {
    let h = &head[..head.len().min(4096)];
    if h.starts_with(b"%PDF-")
        || h.windows(5).take(1024).any(|w| w == b"%PDF-")
            && h.iter().take(1024).all(|c| *c != 0)
            && h.starts_with(b"\xef\xbb\xbf%PDF")
    {
        return Kind::Pdf;
    }
    if h.starts_with(&[0xff, 0xd8, 0xff]) {
        return Kind::Jpeg;
    }
    if h.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Kind::Png;
    }
    if h.starts_with(b"RaS2") || h.starts_with(b"RaS3") || h.starts_with(b"RaSt") {
        return Kind::PwgRaster;
    }
    if h.starts_with(b"UNIRAST\0") {
        return Kind::Urf;
    }
    let s = skip_pjl(h);
    if s.starts_with(b") HP-PCL XL") {
        return Kind::PclXl;
    }
    if s.starts_with(b"%!PS") {
        return Kind::PostScript;
    }
    if s.starts_with(b"\x1bE") || s.starts_with(b"\x1b&") || s.starts_with(b"\x1b*") {
        return Kind::Pcl;
    }
    if !h.is_empty()
        && std::str::from_utf8(h)
            .is_ok_and(|t| t.chars().all(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t' | '\x0c')))
    {
        return Kind::Text;
    }
    // a UTF-8 sequence cut at the end of the window is still text
    if let Err(e) = std::str::from_utf8(h)
        && e.error_len().is_none()
        && h[..e.valid_up_to()].iter().all(|c| !c.is_ascii_control() || matches!(c, b'\n' | b'\r' | b'\t' | 0x0c))
        && e.valid_up_to() > 0
    {
        return Kind::Text;
    }
    Kind::Unknown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds() {
        assert_eq!(sniff(b"%PDF-1.7\n"), Kind::Pdf);
        assert_eq!(sniff(&[0xff, 0xd8, 0xff, 0xe0]), Kind::Jpeg);
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\nxxxx"), Kind::Png);
        assert_eq!(sniff(b"RaS2\0\0"), Kind::PwgRaster);
        assert_eq!(sniff(b"UNIRAST\0\0\0\0\x01"), Kind::Urf);
        assert_eq!(sniff(b"\x1b%-12345X@PJL JOB\r\n@PJL ENTER LANGUAGE=PCLXL\r\n) HP-PCL XL;2;0\n"), Kind::PclXl);
        assert_eq!(sniff(b"\x1b%-12345X@PJL ENTER LANGUAGE=POSTSCRIPT\r\n%!PS-Adobe-3.0\n"), Kind::PostScript);
        assert_eq!(sniff(b"%!PS\n"), Kind::PostScript);
        assert_eq!(sniff(b"\x1bE\x1b&l26A"), Kind::Pcl);
        assert_eq!(sniff("hello wörld\n".as_bytes()), Kind::Text);
        assert_eq!(sniff(&[0, 1, 2, 3, 4]), Kind::Unknown);
        assert_eq!(sniff(b""), Kind::Unknown);
    }
}
