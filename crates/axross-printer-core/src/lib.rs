//! axross-printer core: the types every other crate shares - printer URIs,
//! page description languages, capabilities, job options, errors with their
//! CLI exit codes, cancel tokens and deadlines, and the printer store with
//! the TLS pins (files only, no network).
// (the shared i18n kit file reads the Windows UI language through kernel32: its module allows unsafe)
#![deny(unsafe_code)]

#[macro_use]
#[allow(clippy::manual_range_contains, unsafe_code)]
#[rustfmt::skip]
pub mod i18n;
pub mod cancel;
pub mod caps;
pub mod error;
pub mod job;
pub mod lang;
pub mod net;
pub mod store;
pub mod text;
pub mod uri;

pub use cancel::{CancelToken, Deadline};
pub use caps::{Capabilities, JobInfo, JobState, PrinterState, PrinterStatus, Supply};
pub use error::{Error, Result};
pub use job::{Color, Duplex, JobOptions, Orientation, PageRanges, Quality, Scaling};
pub use lang::Language;
pub use store::{Config, SavedPrinter, Settings, SettingsLoad, Store, UiSettings};
pub use uri::{PrinterUri, Scheme};

#[cfg(test)]
mod i18n_tests;

/// The texts of the four languages (`i18n/*.tsv`), compiled in. One set for every crate of the
/// tool: the other crates use `axross_printer_core::t!` and call [`init_language`] once.
pub const CATALOGS: i18n::Catalogs = i18n_catalogs!("../i18n");

/// Choose the language (`--lang`, then the setting, then `AXROSS_LANG` and the system) and load the
/// catalogs. Call once at the start of a program, before the first text.
pub fn init_language(cli: Option<i18n::Lang>, setting: Option<&str>) -> i18n::Lang {
    let over = cli.map(|l| l.code().to_string()).or_else(|| setting.map(str::to_string));
    i18n::init(CATALOGS, over.as_deref())
}

/// The language for a test that compares texts: English, loaded once for the whole test process.
pub fn use_english_for_tests() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| i18n::load(CATALOGS, i18n::Lang::En));
}
