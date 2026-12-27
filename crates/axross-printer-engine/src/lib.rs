//! axross-printer engine: the one place that knows both what the printer can
//! take and what the document is. The CLI and the GUI call exactly this API
//! (every GUI action has a CLI equivalent). Everything here blocks: callers
//! run it on a worker thread and hold a [`Ctx`] with a cancel token.
#![forbid(unsafe_code)]

#[macro_use]
extern crate axross_printer_core;

pub mod ctx;
pub mod history;
pub mod info;
pub mod plan;
pub mod run;
pub mod scan;
pub mod upgrade;

pub use ctx::{Ctx, PrinterSpec, ScanPolicy, resolve};
pub use info::{PrinterInfo, cancel_job, identify, jobs, printer_info, printer_status, probe_printer};
pub use plan::{Mode, Plan, plan_job};
pub use run::{Event, JobResult, ScanWarning, preview, print_file};
