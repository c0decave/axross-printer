//! axross-printer raw: port 9100 (AppSocket/JetDirect), PJL job wrapping and
//! read-only status queries, and LPD (RFC 1179).
#![forbid(unsafe_code)]

#[macro_use]
extern crate axross_printer_core;

pub mod lpd;
pub mod pjl;
pub mod socket9100;

pub use socket9100::send_raw;
