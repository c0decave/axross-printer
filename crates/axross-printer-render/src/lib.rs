//! axross-printer render: input documents to pages of pixels, under a hard
//! time and memory budget. PDF through hayro (pure Rust, pre-1.0: untrusted
//! input, so every render runs on a worker thread with a deadline), images
//! through the `image` crate with decoder limits, plain text through a
//! generated PDF.
#![forbid(unsafe_code)]

#[macro_use]
extern crate axross_printer_core;

pub mod doc;
pub mod guard;
pub mod layout;
pub mod sniff;
pub mod text;
pub mod wrap;

pub use doc::{
    Budget, Document, PageStream, RenderTarget, active_workers, live_stragglers, open_bytes, page_stream, render_pages,
};
pub use sniff::{Kind, sniff};
