//! Page description languages and document formats a printer can take.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    Pdf,
    /// PWG Raster (`image/pwg-raster`)
    Pwg,
    /// Apple Raster (`image/urf`)
    Urf,
    Pclm,
    /// PCL 6 / PCL XL
    Pclxl,
    /// PCL 5
    Pcl,
    PostScript,
    Jpeg,
    Text,
}

impl Language {
    pub const ALL: [Language; 9] = [
        Language::Pdf,
        Language::Pwg,
        Language::Urf,
        Language::Pclm,
        Language::Pclxl,
        Language::Pcl,
        Language::PostScript,
        Language::Jpeg,
        Language::Text,
    ];

    pub fn mime(self) -> &'static str {
        match self {
            Language::Pdf => "application/pdf",
            Language::Pwg => "image/pwg-raster",
            Language::Urf => "image/urf",
            Language::Pclm => "application/PCLm",
            Language::Pclxl => "application/vnd.hp-PCLXL",
            Language::Pcl => "application/vnd.hp-PCL",
            Language::PostScript => "application/postscript",
            Language::Jpeg => "image/jpeg",
            Language::Text => "text/plain",
        }
    }

    pub fn from_mime(m: &str) -> Option<Language> {
        let m = m.trim().to_ascii_lowercase();
        Some(match m.as_str() {
            "application/pdf" => Language::Pdf,
            "image/pwg-raster" => Language::Pwg,
            "image/urf" => Language::Urf,
            "application/pclm" => Language::Pclm,
            "application/vnd.hp-pclxl" => Language::Pclxl,
            "application/vnd.hp-pcl" => Language::Pcl,
            "application/postscript" => Language::PostScript,
            "image/jpeg" => Language::Jpeg,
            "text/plain" => Language::Text,
            _ => return None,
        })
    }

    /// The name used on the command line and in `printers.toml`.
    pub fn name(self) -> &'static str {
        match self {
            Language::Pdf => "pdf",
            Language::Pwg => "pwg",
            Language::Urf => "urf",
            Language::Pclm => "pclm",
            Language::Pclxl => "pclxl",
            Language::Pcl => "pcl",
            Language::PostScript => "ps",
            Language::Jpeg => "jpeg",
            Language::Text => "text",
        }
    }

    pub fn from_name(s: &str) -> Option<Language> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "pdf" => Language::Pdf,
            "pwg" | "pwg-raster" => Language::Pwg,
            "urf" => Language::Urf,
            "pclm" => Language::Pclm,
            "pclxl" | "pcl6" | "pcl-xl" => Language::Pclxl,
            "pcl" | "pcl5" => Language::Pcl,
            "ps" | "postscript" => Language::PostScript,
            "jpeg" | "jpg" => Language::Jpeg,
            "text" | "txt" => Language::Text,
            _ => return None,
        })
    }

    /// The `LANGUAGE=` value of `@PJL ENTER LANGUAGE=` (None: not enterable).
    pub fn pjl_language(self) -> Option<&'static str> {
        match self {
            Language::Pdf => Some("PDF"),
            Language::Pclxl => Some("PCLXL"),
            Language::Pcl => Some("PCL"),
            Language::PostScript => Some("POSTSCRIPT"),
            _ => None,
        }
    }

    /// A language name of an IEEE 1284 `CMD:`/`COMMAND SET:` field, a PJL
    /// `LANGUAGES` list, an mDNS `pdl` list or a Printer-MIB interpreter
    /// family, to ours.
    pub fn from_probe_name(s: &str) -> Option<Language> {
        let u = s.trim().to_ascii_uppercase();
        let u = u.split(|c: char| c == ' ' || c == '(').next().unwrap_or("");
        if let Some(l) = Language::from_mime(&u.to_ascii_lowercase()) {
            return Some(l);
        }
        Some(match u {
            "PCLXL" | "PCL6" | "PCL-XL" | "PCLXL3" | "XL" => Language::Pclxl,
            "PCL" | "PCL5" | "PCL5E" | "PCL5C" | "PCL3" | "PCL3GUI" => Language::Pcl,
            "POSTSCRIPT" | "PS" | "PS2" | "PS3" | "POSTSCRIPT2" | "POSTSCRIPT3" | "PDF-PS" => Language::PostScript,
            "PDF" => Language::Pdf,
            "PWG" | "PWGRASTER" => Language::Pwg,
            "URF" => Language::Urf,
            "PCLM" => Language::Pclm,
            "JPEG" => Language::Jpeg,
            _ => return None,
        })
    }

    /// Is this a raster language (the page is rendered to pixels by us)?
    pub fn is_raster(self) -> bool {
        matches!(self, Language::Pwg | Language::Urf | Language::Pclm | Language::Pclxl | Language::Pcl)
    }
}

impl std::fmt::Display for Language {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_mimes_round_trip() {
        for l in Language::ALL {
            assert_eq!(Language::from_name(l.name()), Some(l));
            assert_eq!(Language::from_mime(l.mime()), Some(l));
        }
    }

    #[test]
    fn probe_names() {
        assert_eq!(Language::from_probe_name("PCLXL"), Some(Language::Pclxl));
        assert_eq!(Language::from_probe_name("POSTSCRIPT 3"), Some(Language::PostScript));
        assert_eq!(Language::from_probe_name("ESCPR"), None);
    }
}
