//! Text output of the CLI.

use axross_printer_core::Error;
use axross_printer_core::caps::{Capabilities, JobInfo, PrinterState, PrinterStatus, Supply};
use axross_printer_core::error::TrustError;

pub fn error(e: &Error) {
    match e {
        Error::Refused(r) => {
            eprintln!("axross-printer: {e}");
            eprintln!("{}", refusal_hint(r.kind));
        }
        Error::Trust(TrustError::Unknown(c)) => {
            eprintln!("axross-printer: the certificate of {} is not trusted yet", c.host);
            print_cert(c);
            eprintln!(
                "Compare the fingerprint with the printer's own display or web page, then run again with\n  --trust-fingerprint {}",
                c.fingerprint_display()
            );
        }
        Error::Trust(TrustError::Changed { old_sha256, new }) => {
            eprintln!("axross-printer: THE CERTIFICATE OF {} CHANGED", new.host);
            eprintln!("  pinned : {}", axross_printer_core::error::fingerprint_display(old_sha256));
            print_cert(new);
            eprintln!(
                "This can be a firmware update or someone in the way. If you know the change is yours, replace the pin explicitly:\n  --trust-fingerprint {} --replace-pin",
                new.fingerprint_display()
            );
        }
        e => eprintln!("axross-printer: {e}"),
    }
}

pub fn print_cert(c: &axross_printer_core::error::CertInfo) {
    eprintln!("  now    : {}", c.fingerprint_display());
    eprintln!("  subject: {}", c.subject);
    eprintln!("  issuer : {}{}", c.issuer, if c.self_signed { " (self-signed)" } else { "" });
    eprintln!("  valid  : {} to {}", c.not_before, c.not_after);
}

pub fn state_name(s: PrinterState) -> &'static str {
    match s {
        PrinterState::Idle => "idle",
        PrinterState::Processing => "printing",
        PrinterState::Stopped => "stopped",
        PrinterState::Unknown => "unknown",
    }
}

pub fn bar(level: Option<u8>) -> String {
    match level {
        Some(l) => {
            let n = (l as usize * 20).div_ceil(100).min(20);
            format!("[{}{}] {l:>3}%", "#".repeat(n), "-".repeat(20 - n))
        }
        None => "[????????????????????]  ?".to_string(),
    }
}

pub fn supply_line(s: &Supply) -> String {
    format!(
        "  {:<28} {}{}",
        axross_printer_core::text::sanitize(&s.name, 28),
        bar(s.level),
        if s.low { "  LOW" } else { "" }
    )
}

pub fn print_status(st: &PrinterStatus) {
    println!(
        "state    : {}{}",
        state_name(st.state),
        match st.accepting_jobs {
            Some(false) => " (not accepting jobs)",
            _ => "",
        }
    );
    if !st.reasons.is_empty() && st.reasons != ["none"] {
        println!("reasons  : {}", st.reasons.join(", "));
    }
    if !st.message.is_empty() {
        println!("message  : {}", st.message);
    }
    if let Some(p) = st.page_count {
        println!("pages    : {p} printed");
    }
    if !st.supplies.is_empty() {
        println!("supplies :");
        for s in &st.supplies {
            println!("{}", supply_line(s));
        }
    }
    if !st.sources.is_empty() {
        println!("source   : {}", st.sources.join(", "));
    }
}

pub fn print_caps(c: &Capabilities) {
    let line = |k: &str, v: &str| {
        if !v.is_empty() {
            println!("{k:<10}: {v}");
        }
    };
    line("model", &c.make_model);
    line("info", &c.info);
    line("location", &c.location);
    line("uuid", &c.uuid);
    line("device id", &c.device_id);
    line("ipp", &c.ipp_versions.join(" "));
    line("features", &c.ipp_features.join(" "));
    line("formats", &c.formats.join(" "));
    line("preferred", &c.format_preferred);
    let res = |v: &[(u32, u32)]| {
        v.iter().map(|(x, y)| if x == y { format!("{x}") } else { format!("{x}x{y}") }).collect::<Vec<_>>().join(" ")
    };
    line("pwg dpi", &res(&c.pwg_resolutions));
    line("pwg types", &c.pwg_color_types.join(" "));
    line("urf", &c.urf.join(" "));
    line("pclm dpi", &res(&c.pclm_resolutions));
    line("colour", &c.color_modes.join(" "));
    line("sides", &c.sides.join(" "));
    line("media", &c.media.join(" "));
    line("loaded", &c.media_ready.join(" "));
    line("dpi", &res(&c.resolutions));
    line("copies", &c.copies_max.map(|m| format!("1-{m}")).unwrap_or_default());
    line("ranges", if c.page_ranges { "page-ranges supported" } else { "" });
    line("auth", &c.auth.join(" "));
    line("security", &c.security.join(" "));
}

pub fn job_line(j: &JobInfo) -> String {
    format!("{:>6}  {:<10} {:<12} {}", j.id, j.state.name(), axross_printer_core::text::sanitize(&j.user, 12), j.name)
}

/// What the user can do next, in the words of the command line (the GUI has
/// its own text).
pub fn refusal_hint(kind: axross_printer_core::error::RefusalKind) -> &'static str {
    use axross_printer_core::error::RefusalKind;
    match kind {
        RefusalKind::DynamicCode => {
            "This is a warning, not a verdict: many drivers write PostScript like this. If you trust the file, send it for this one job with --allow-dynamic-ps. \
Otherwise print a PDF or an image: axross-printer converts those itself and the printer never runs the author's program (docs/SCANNER.md)."
        }
        RefusalKind::Control => {
            "The scanner is a heuristic, not a guarantee (docs/SCANNER.md). If you wrote or fully trust the file, send it with --allow-printer-control; otherwise print a PDF or an image, which axross-printer converts itself."
        }
    }
}

