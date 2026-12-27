//! Text output of the CLI.

use axross_printer_core::Error;
use axross_printer_core::caps::{Capabilities, JobInfo, PrinterState, PrinterStatus, Supply};
use axross_printer_core::error::TrustError;

pub fn error(e: &Error) {
    let prog = "axross-printer";
    match e {
        Error::Refused(r) => {
            eprintln!("{prog}: {e}");
            eprintln!("{}", refusal_hint(r.kind));
        }
        Error::Trust(TrustError::Unknown(c)) => {
            eprintln!("{prog}: {}", t!("cli.trust.not_trusted", host = c.host.as_str()));
            print_cert(c);
            eprintln!("{}\n  --trust-fingerprint {}", t!("cli.trust.compare"), c.fingerprint_display());
        }
        Error::Trust(TrustError::Changed { old_sha256, new }) => {
            eprintln!("{prog}: {}", t!("cli.trust.changed", host = new.host.as_str()));
            eprintln!(
                "{}",
                field(&t!("cli.label.pinned"), &axross_printer_core::error::fingerprint_display(old_sha256))
            );
            print_cert(new);
            eprintln!(
                "{}\n  --trust-fingerprint {} --replace-pin",
                t!("cli.trust.changed_hint"),
                new.fingerprint_display()
            );
        }
        e => eprintln!("{prog}: {e}"),
    }
}

/// `label : value`, the labels padded to one width so the colons line up (in any language).
pub fn field(label: &str, value: &str) -> String {
    let pad = 12usize.saturating_sub(label.chars().count());
    format!("{label}{}: {value}", " ".repeat(pad))
}

pub fn print_cert(c: &axross_printer_core::error::CertInfo) {
    eprintln!("{}", field(&t!("cli.label.now"), &c.fingerprint_display()));
    eprintln!("{}", field(&t!("cli.label.subject"), &c.subject));
    eprintln!(
        "{}",
        field(
            &t!("cli.label.issuer"),
            &format!(
                "{}{}",
                c.issuer,
                if c.self_signed { format!(" ({})", t!("cli.label.self_signed")) } else { String::new() }
            )
        )
    );
    eprintln!(
        "{}",
        field(
            &t!("cli.label.valid"),
            &t!("cli.label.valid_range", from = c.not_before.as_str(), to = c.not_after.as_str())
        )
    );
}

pub fn state_name(s: PrinterState) -> String {
    s.label()
}

pub fn job_state_name(s: axross_printer_core::JobState) -> String {
    s.label()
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
        if s.low { format!("  {}", t!("cli.label.low")) } else { String::new() }
    )
}

pub fn print_status(st: &PrinterStatus) {
    println!(
        "{}",
        field(
            &t!("cli.label.state"),
            &format!(
                "{}{}",
                state_name(st.state),
                match st.accepting_jobs {
                    Some(false) => format!(" ({})", t!("cli.label.not_accepting")),
                    _ => String::new(),
                }
            )
        )
    );
    if !st.reasons.is_empty() && st.reasons != ["none"] {
        // (the raw keyword stays; a description of the common ones goes next to it)
        let reasons: Vec<String> = st
            .reasons
            .iter()
            .map(|r| match axross_printer_core::caps::reason_description(r) {
                Some(d) => format!("{r} ({d})"),
                None => r.clone(),
            })
            .collect();
        println!("{}", field(&t!("cli.label.reasons"), &reasons.join(", ")));
    }
    if !st.message.is_empty() {
        println!("{}", field(&t!("cli.label.message"), &st.message));
    }
    if let Some(p) = st.page_count {
        println!("{}", field(&t!("cli.label.pages"), &t!("cli.label.pages_printed", count = p)));
    }
    if !st.supplies.is_empty() {
        println!("{}", field(&t!("cli.label.supplies"), ""));
        for s in &st.supplies {
            println!("{}", supply_line(s));
        }
    }
    if !st.sources.is_empty() {
        println!("{}", field(&t!("cli.label.source"), &st.sources.join(", ")));
    }
}

pub fn print_caps(c: &Capabilities) {
    let line = |k: String, v: &str| {
        if !v.is_empty() {
            println!("{}", field(&k, v));
        }
    };
    line(t!("cli.label.model"), &c.make_model);
    line(t!("cli.label.info"), &c.info);
    line(t!("cli.label.location"), &c.location);
    line("uuid".into(), &c.uuid);
    line(t!("cli.label.device_id"), &c.device_id);
    line("ipp".into(), &c.ipp_versions.join(" "));
    line(t!("cli.label.features"), &c.ipp_features.join(" "));
    line(t!("cli.label.formats"), &c.formats.join(" "));
    line(t!("cli.label.preferred"), &c.format_preferred);
    let res = |v: &[(u32, u32)]| {
        v.iter().map(|(x, y)| if x == y { format!("{x}") } else { format!("{x}x{y}") }).collect::<Vec<_>>().join(" ")
    };
    line("pwg dpi".into(), &res(&c.pwg_resolutions));
    line("pwg types".into(), &c.pwg_color_types.join(" "));
    line("urf".into(), &c.urf.join(" "));
    line("pclm dpi".into(), &res(&c.pclm_resolutions));
    line(t!("cli.label.colour"), &c.color_modes.join(" "));
    line(t!("cli.label.sides"), &c.sides.join(" "));
    line(t!("cli.label.media"), &c.media.join(" "));
    line(t!("cli.label.loaded"), &c.media_ready.join(" "));
    line("dpi".into(), &res(&c.resolutions));
    line(t!("cli.label.copies"), &c.copies_max.map(|m| format!("1-{m}")).unwrap_or_default());
    line(t!("cli.label.ranges"), &if c.page_ranges { t!("cli.label.ranges_ok") } else { String::new() });
    line(t!("cli.label.auth"), &c.auth.join(" "));
    line(t!("cli.label.security"), &c.security.join(" "));
}

pub fn job_line(j: &JobInfo) -> String {
    format!("{:>6}  {:<10} {:<12} {}", j.id, j.state.label(), axross_printer_core::text::sanitize(&j.user, 12), j.name)
}

/// What the user can do next, in the words of the command line (the GUI has
/// its own text).
pub fn refusal_hint(kind: axross_printer_core::error::RefusalKind) -> String {
    use axross_printer_core::error::RefusalKind;
    match kind {
        RefusalKind::DynamicCode => t!("cli.hint.dynamic"),
        RefusalKind::Control => t!("cli.hint.control"),
    }
}
