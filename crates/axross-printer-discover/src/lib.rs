//! axross-printer discover: printers on the local link (mDNS/DNS-SD), their
//! status through SNMP (own minimal BER, read-only GET/GETNEXT), and the
//! opt-in subnet probe.
#![forbid(unsafe_code)]

#[macro_use]
extern crate axross_printer_core;

pub mod ber;
pub mod mdns;
pub mod probe;
pub mod snmp;

pub use mdns::{Discovered, browse};
