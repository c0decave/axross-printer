//! Asking a printer about itself: capabilities, status, supplies, jobs.

use crate::ctx::{Ctx, PrinterSpec};
use axross_printer_core::caps::{Capabilities, JobInfo, PrinterStatus};
use axross_printer_core::{Error, Language, Result, Scheme};
use axross_printer_discover::snmp;
use axross_printer_raw::pjl::{self, Query};
use std::time::Duration;

#[derive(Clone, Debug, Default)]
pub struct PrinterInfo {
    pub caps: Capabilities,
    pub status: PrinterStatus,
    /// What the printer is known to speak, with where that came from
    /// (`ipp`, `profile`, `pjl`, `snmp`, `usb-1284`).
    pub languages: Vec<(Language, &'static str)>,
    pub notes: Vec<String>,
}

fn add_lang(v: &mut Vec<(Language, &'static str)>, l: Language, src: &'static str) {
    if !v.iter().any(|(x, _)| *x == l) {
        v.push((l, src));
    }
}

fn merge_status(into: &mut PrinterStatus, other: PrinterStatus) {
    if into.state == axross_printer_core::PrinterState::Unknown {
        into.state = other.state;
    }
    if into.reasons.is_empty() {
        into.reasons = other.reasons;
    }
    if into.message.is_empty() {
        into.message = other.message;
    }
    if into.supplies.is_empty() {
        into.supplies = other.supplies;
    }
    if into.page_count.is_none() {
        into.page_count = other.page_count;
    }
    if into.accepting_jobs.is_none() {
        into.accepting_jobs = other.accepting_jobs;
    }
    for s in other.sources {
        if !into.sources.contains(&s) {
            into.sources.push(s);
        }
    }
}

/// Status of a raw, LPD or USB printer: SNMP and PJL, each best effort.
fn side_channel_status(spec: &PrinterSpec, ctx: &Ctx, info: &mut PrinterInfo, probe: bool) -> Result<()> {
    let host = spec.uri.host.clone();
    // is anything there? (one connect, short): a dead address fails here, once
    let tcp = axross_printer_core::net::connect(
        &host,
        spec.uri.port,
        axross_printer_core::Deadline::after(ctx.timeout.min(Duration::from_secs(3))),
        &ctx.cancel,
    );
    let tcp_err = match tcp {
        Ok(_) => None,
        Err(Error::Cancelled) => return Err(Error::Cancelled),
        Err(e) => Some(e),
    };
    if spec.saved.snmp && spec.uri.scheme != Scheme::Usb {
        match snmp::printer_info(&host, 161, &ctx.snmp_community, Duration::from_secs(4), &ctx.cancel) {
            Ok(s) => {
                if info.caps.make_model.is_empty() {
                    info.caps.make_model = if s.name.is_empty() { s.descr.clone() } else { s.name.clone() };
                }
                for l in s.languages {
                    add_lang(&mut info.languages, l, "snmp");
                }
                merge_status(&mut info.status, s.status);
            }
            Err(Error::Cancelled) => {}
            Err(e) => info.notes.push(format!("SNMP: {e}")),
        }
    }
    // PJL goes out only when the printer's profile says it speaks PJL (status
    // polling, refreshes) or when the user explicitly probes the printer
    // (`add`, `info`, the add dialog): a printer without PJL prints the text
    // as a page, and a single-connection raw port can be blocked by a status
    // query while a real job needs it
    if spec.uri.scheme == Scheme::Socket && tcp_err.is_none() && (spec.saved.pjl || probe) {
        if let Ok(Some(r)) = axross_printer_raw::socket9100::pjl_query(
            &spec.uri,
            Query::Status,
            Duration::from_millis(1500),
            &ctx.cancel,
        ) {
            merge_status(&mut info.status, pjl::status_of(&r));
        }
        if let Ok(Some(r)) = axross_printer_raw::socket9100::pjl_query(
            &spec.uri,
            Query::Config,
            Duration::from_millis(1500),
            &ctx.cancel,
        ) {
            for l in pjl::languages_of(&r) {
                add_lang(&mut info.languages, l, "pjl");
            }
        }
        if info.caps.make_model.is_empty()
            && let Ok(Some(r)) = axross_printer_raw::socket9100::pjl_query(
                &spec.uri,
                Query::Id,
                Duration::from_millis(1500),
                &ctx.cancel,
            )
        {
            info.caps.make_model = r.lines.first().map(|l| l.trim_matches('"').to_string()).unwrap_or_default();
        }
    }
    if spec.uri.scheme == Scheme::Lpd
        && tcp_err.is_none()
        && let Ok(t) = axross_printer_raw::lpd::queue_status(
            &spec.uri,
            axross_printer_core::Deadline::after(Duration::from_secs(4)),
            &ctx.cancel,
        )
    {
        if info.status.message.is_empty() {
            info.status.message = t.lines().next().unwrap_or("").trim().to_string();
        }
        if !info.status.sources.contains(&"lpd".to_string()) {
            info.status.sources.push("lpd".into());
        }
    }
    if let Some(e) = tcp_err {
        // nothing answered on the TCP port and SNMP said nothing either: unreachable
        if info.status.sources.is_empty() {
            return Err(e);
        }
        info.notes.push(format!("{}: {e}", spec.uri.authority()));
    }
    Ok(())
}

/// What the printer says about itself, for a refresh: PJL is asked only of
/// printers whose profile says `pjl`.
pub fn printer_info(spec: &PrinterSpec, ctx: &Ctx) -> Result<PrinterInfo> {
    printer_info_for(spec, ctx, false)
}

/// The same, for an explicit probe by the user (`add`, `info`): PJL is asked of
/// a raw printer whatever its profile says, to find out what it speaks.
pub fn probe_printer(spec: &PrinterSpec, ctx: &Ctx) -> Result<PrinterInfo> {
    printer_info_for(spec, ctx, true)
}

fn printer_info_for(spec: &PrinterSpec, ctx: &Ctx, probe: bool) -> Result<PrinterInfo> {
    let mut info = PrinterInfo::default();
    match spec.uri.scheme {
        Scheme::Ipp | Scheme::Ipps => {
            let (caps, st) = spec.with_ipp(ctx, |c| c.capabilities())?;
            for l in caps.languages() {
                add_lang(&mut info.languages, l, "ipp");
            }
            info.caps = caps;
            info.status = st;
        }
        Scheme::Usb => {
            let p = axross_printer_usb::find(&spec.uri)?;
            info.caps.make_model = format!("{} {}", p.make, p.model).trim().to_string();
            info.caps.device_id = p.device_id.clone();
            for l in &p.languages {
                add_lang(&mut info.languages, *l, "usb-1284");
            }
            info.status.sources.push("usb".into());
            info.notes.push("USB printers report no status over the bus here".into());
        }
        Scheme::Socket | Scheme::Lpd => {
            side_channel_status(spec, ctx, &mut info, probe)?;
        }
    }
    if let Some(l) = spec.saved.language {
        add_lang(&mut info.languages, l, "profile");
    }
    Ok(info)
}

pub fn printer_status(spec: &PrinterSpec, ctx: &Ctx) -> Result<PrinterStatus> {
    match spec.uri.scheme {
        Scheme::Ipp | Scheme::Ipps => spec.with_ipp(ctx, |c| c.status()),
        Scheme::Usb => {
            axross_printer_usb::find(&spec.uri)?;
            Ok(PrinterStatus { sources: vec!["usb".into()], message: "connected".into(), ..Default::default() })
        }
        _ => {
            let mut i = PrinterInfo::default();
            side_channel_status(spec, ctx, &mut i, false)?;
            if i.status.sources.is_empty() {
                i.status.message = "reachable; this printer reports no status".into();
            }
            Ok(i.status)
        }
    }
}

pub fn jobs(spec: &PrinterSpec, ctx: &Ctx, all: bool) -> Result<Vec<JobInfo>> {
    if !spec.is_ipp() {
        return Err(Error::Unsupported(
            "only IPP printers have a job list (raw, LPD and USB printers give none back)".into(),
        ));
    }
    spec.with_ipp(ctx, |c| {
        let mut v = c.get_jobs(false, !all)?;
        if all {
            v.extend(c.get_jobs(true, false).unwrap_or_default());
        }
        Ok(v)
    })
}

pub fn cancel_job(spec: &PrinterSpec, ctx: &Ctx, id: u32) -> Result<()> {
    if !spec.is_ipp() {
        return Err(Error::Unsupported("only IPP jobs can be cancelled".into()));
    }
    spec.with_ipp(ctx, |c| c.cancel_job(id))
}

pub fn identify(spec: &PrinterSpec, ctx: &Ctx) -> Result<()> {
    if !spec.is_ipp() {
        return Err(Error::Unsupported("Identify-Printer is an IPP operation".into()));
    }
    spec.with_ipp(ctx, |c| c.identify())
}
