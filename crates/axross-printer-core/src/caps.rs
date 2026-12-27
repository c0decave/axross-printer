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
            if let Some(l) = Language::from_mime(f)
                && !v.contains(&l)
            {
                v.push(l);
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
    /// The state in the language in use (`name` is the IPP keyword, for JSON and logs).
    pub fn label(self) -> String {
        match self {
            JobState::Pending => t!("job.state.pending"),
            JobState::Held => t!("job.state.held"),
            JobState::Processing => t!("job.state.processing"),
            JobState::Stopped => t!("job.state.stopped"),
            JobState::Canceled => t!("job.state.canceled"),
            JobState::Aborted => t!("job.state.aborted"),
            JobState::Completed => t!("job.state.completed"),
            JobState::Unknown => t!("job.state.unknown"),
        }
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

impl PrinterState {
    /// The state in the language in use.
    pub fn label(self) -> String {
        match self {
            PrinterState::Idle => t!("printer.state.idle"),
            PrinterState::Processing => t!("printer.state.processing"),
            PrinterState::Stopped => t!("printer.state.stopped"),
            PrinterState::Unknown => t!("printer.state.unknown"),
        }
    }
}

/// A description of an IPP `printer-state-reasons` keyword in the language in use, for the
/// keywords people meet most; `None` for any other. The keyword itself is shown raw next to it.
pub fn reason_description(keyword: &str) -> Option<String> {
    let base = keyword
        .strip_suffix("-error")
        .or_else(|| keyword.strip_suffix("-warning"))
        .or_else(|| keyword.strip_suffix("-report"))
        .unwrap_or(keyword);
    let key = match base {
        "none" => return None,
        "paused" => "reason.paused",
        "offline" => "reason.offline",
        "other" => "reason.unspecified",
        "toner-low" | "marker-supply-low" => "reason.supply_low",
        "toner-empty" | "marker-supply-empty" => "reason.supply_empty",
        "media-low" => "reason.media_low",
        "media-empty" | "media-needed" => "reason.media_empty",
        "media-jam" => "reason.media_jam",
        "cover-open" | "door-open" | "interlock-open" => "reason.cover_open",
        "input-tray-missing" => "reason.tray_missing",
        "output-area-full" | "output-tray-missing" => "reason.output_full",
        "marker-waste-almost-full" | "marker-waste-full" => "reason.waste_full",
        "spool-area-full" => "reason.spool_full",
        "shutdown" => "reason.shutdown",
        "connecting-to-device" => "reason.connecting",
        "timed-out" => "reason.timed_out",
        "moving-to-paused" => "reason.pausing",
        "opc-life-over" | "developer-empty" | "fuser-over-temp" | "fuser-under-temp" => "reason.service",
        _ => return None,
    };
    Some(crate::i18n::tr(key, &[]))
}
