//! axross-printer IPP: the codec (RFC 8010), a small HTTP/1.1 client, TLS with
//! trust on first use, and the IPP operations.
#![forbid(unsafe_code)]

#[macro_use]
extern crate axross_printer_core;

pub mod cert;
pub mod client;
pub mod codec;
pub mod http;
pub use axross_printer_core::net;
#[cfg(test)]
mod testcert;
pub mod tls;

pub use client::{DocSource, IppClient, host_header, job_attributes, match_media, parse_caps, parse_job, parse_status};
pub use tls::TrustMode;
