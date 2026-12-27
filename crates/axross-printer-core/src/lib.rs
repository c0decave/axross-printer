//! axross-printer core: the types every other crate shares - printer URIs,
//! page description languages, capabilities, job options, errors with their
//! CLI exit codes, cancel tokens and deadlines, and the printer store with
//! the TLS pins (files only, no network).
#![forbid(unsafe_code)]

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
