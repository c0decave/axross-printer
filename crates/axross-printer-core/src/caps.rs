//! What a printer reports: capabilities, status, supplies, jobs.

use crate::lang::Language;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PrinterState {
    Idle,
    Processing,
    Stopped,
    #[default]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Supply {
    pub name: String,
    /// `toner`, `ink`, `waste`, ... as the printer says (`marker-types`).
    pub kind: String,
    /// 0..=100; None: the printer does not know.
    pub level: Option<u8>,
    /// `#rrggbb` from `marker-colors`.
    pub color: Option<String>,
    pub low: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PrinterStatus {
    pub state: PrinterState,
    pub reasons: Vec<String>,
    pub message: String,
    pub accepting_jobs: Option<bool>,
    pub supplies: Vec<Supply>,
    pub page_count: Option<u64>,
    /// Where each piece came from, for the info output (`ipp`, `snmp`, `pjl`).
    pub sources: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Capabilities {
    pub make_model: String,
    pub info: String,
    pub location: String,
    pub uuid: String,
    pub device_id: String,
    pub ipp_versions: Vec<String>,
    pub ipp_features: Vec<String>,
    /// Every `document-format-supported` MIME type, verbatim.
    pub formats: Vec<String>,
    pub format_default: String,
    pub format_preferred: String,
    pub operations: Vec<u16>,
    pub pwg_resolutions: Vec<(u32, u32)>,
    pub pwg_color_types: Vec<String>,
    /// `pwg-raster-document-sheet-back`: normal, rotated, manual-tumble, flipped.
    pub pwg_sheet_back: String,
    /// `urf-supported` tokens: `V1.4`, `W8`, `SRGB24`, `RS300-600`, `DM1`, ...
    pub urf: Vec<String>,
    pub pclm_resolutions: Vec<(u32, u32)>,
    pub pclm_strip_height: Option<u32>,
    pub pclm_compression: Vec<String>,
    pub color_modes: Vec<String>,
    pub sides: Vec<String>,
    pub media: Vec<String>,
    pub media_ready: Vec<String>,
    pub media_default: String,
    pub resolutions: Vec<(u32, u32)>,
    pub qualities: Vec<u32>,
    pub copies_max: Option<u32>,
    pub page_ranges: bool,
    pub auth: Vec<String>,
    pub security: Vec<String>,
}

impl Capabilities {
    /// The languages we know among `formats`, in the printer's order.
    pub fn languages(&self) -> Vec<Language> {
        let mut v = Vec::new();
        for f in &self.formats {
            if let Some(l) = Language::from_mime(f) {
                if !v.contains(&l) {
                    v.push(l);
                }
            }
        }
        // a printer that lists URF tokens speaks URF even when formats is short
        if !self.urf.is_empty() && !v.contains(&Language::Urf) {
            v.push(Language::Urf);
        }
        v
    }

    pub fn supports(&self, l: Language) -> bool {
        self.languages().contains(&l)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum JobState {
    Pending,
    Held,
    Processing,
    Stopped,
    Canceled,
    Aborted,
    Completed,
    Unknown,
}

impl JobState {
    pub fn from_ipp(v: i32) -> JobState {
        match v {
            3 => JobState::Pending,
            4 => JobState::Held,
            5 => JobState::Processing,
            6 => JobState::Stopped,
            7 => JobState::Canceled,
            8 => JobState::Aborted,
            9 => JobState::Completed,
            _ => JobState::Unknown,
        }
    }
    pub fn is_final(self) -> bool {
        matches!(self, JobState::Canceled | JobState::Aborted | JobState::Completed)
    }
    pub fn name(self) -> &'static str {
        match self {
            JobState::Pending => "pending",
            JobState::Held => "held",
            JobState::Processing => "processing",
            JobState::Stopped => "stopped",
            JobState::Canceled => "canceled",
            JobState::Aborted => "aborted",
            JobState::Completed => "completed",
            JobState::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobInfo {
    pub id: u32,
    pub name: String,
    pub user: String,
    pub state: JobState,
    pub reasons: Vec<String>,
    pub size_kib: Option<u32>,
    pub impressions_completed: Option<u32>,
}
