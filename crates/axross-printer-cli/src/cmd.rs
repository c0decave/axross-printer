//! The commands.

use crate::args::{Parsed, Spec, parse};
use crate::out;
use axross_printer_core::error::{TrustError, parse_fingerprint};
use axross_printer_core::job::{Color, Duplex, Orientation, PageRanges, Quality, Scaling};
use axross_printer_core::store::{SavedPrinter, Store, valid_name};
use axross_printer_core::{CancelToken, Error, JobOptions, Language, PrinterUri, Result, Scheme};
use axross_printer_engine::{Ctx, Event, PrinterSpec, resolve, run};
use serde_json::json;
use std::io::{BufRead, IsTerminal, Write};
use std::time::Duration;

const CONN: &[(&str, char, bool)] = &[
    ("timeout", ' ', true),
    ("trust-fingerprint", ' ', true),
    ("replace-pin", ' ', false),
    ("insecure-tls", ' ', false),
    ("allow-plain-ipp", ' ', false),
    ("user", ' ', true),
    ("password-file", ' ', true),
    ("password-stdin", ' ', false),
    ("community", ' ', true),
    ("json", ' ', false),
    ("debug", ' ', false),
    ("printer", 'P', true),
    ("allow-printer-control", ' ', false),
    ("allow-dynamic-ps", ' ', false),
    ("no-scan-warnings", ' ', false),
    ("strict-scan", ' ', false),
    ("no-upgrade-check", ' ', false),
];

macro_rules! spec {
    ($($o:expr),* $(,)?) => {{
        const EXTRA: &[(&str, char, bool)] = &[$($o),*];
        const ALL: [(&str, char, bool); CONN.len() + EXTRA.len()] = {
            let mut a = [("", ' ', false); CONN.len() + EXTRA.len()];
            let mut i = 0;
            while i < CONN.len() { a[i] = CONN[i]; i += 1; }
            let mut j = 0;
            while j < EXTRA.len() { a[CONN.len() + j] = EXTRA[j]; j += 1; }
            a
        };
        Spec { opts: &ALL }
    }};
}

fn store() -> Result<Store> {
    match std::env::var_os("AXROSS_PRINTER_CONFIG_DIR") {
        Some(d) if !d.is_empty() => Ok(Store::at(std::path::Path::new(&d))),
        _ => Store::user(),
    }
}

/// The language saved in the settings (none: the system's).
pub fn saved_language() -> Option<String> {
    store().ok()?.load_settings().ok()?.language
}

fn make_ctx(p: &Parsed, store: &Store) -> Result<Ctx> {
    let mut ctx = Ctx::new(store);
    if let Some(w) = &ctx.settings_warning {
        eprintln!("{}: {w}", t!("cli.msg.warning"));
    }
    if let Some(t) = p.num("timeout")? {
        ctx.timeout = Duration::from_secs(t.clamp(1, 600));
    }
    if let Some(fp) = p.get("trust-fingerprint") {
        ctx.trust_fingerprint = Some(parse_fingerprint(fp).ok_or_else(|| Error::Usage(t!("cli.err.trust_fp")))?);
    }
    ctx.replace_pin = p.flag("replace-pin");
    if ctx.replace_pin && ctx.trust_fingerprint.is_none() {
        return Err(Error::Usage(t!("cli.err.replace_pin")));
    }
    ctx.insecure_tls = p.flag("insecure-tls");
    // the scan policy comes from the settings file (default: warn only); the
    // flags win for this run. The two --allow flags mean something only in
    // strict mode and are accepted, with no effect, otherwise.
    if p.flag("strict-scan") && p.flag("no-scan-warnings") {
        return Err(Error::Usage(t!("cli.err.strict_vs_off")));
    }
    if p.flag("strict-scan") {
        ctx.scan = axross_printer_engine::ScanPolicy::Strict;
    } else if p.flag("no-scan-warnings") {
        ctx.scan = axross_printer_engine::ScanPolicy::Off;
    }
    ctx.allow_printer_control = p.flag("allow-printer-control");
    ctx.allow_dynamic_ps = p.flag("allow-dynamic-ps");
    if let Some(c) = p.get("community") {
        ctx.snmp_community = c.to_string();
    }
    // credentials never on the command line
    if let Some(user) = p.get("user") {
        let pw = if let Some(f) = p.get("password-file") {
            let t = std::fs::read_to_string(f).map_err(|e| Error::Local(format!("{f}: {e}")))?;
            t.lines().next().unwrap_or("").to_string()
        } else if p.flag("password-stdin") {
            let mut l = String::new();
            std::io::stdin().lock().read_line(&mut l).map_err(Error::from)?;
            l.trim_end_matches(['\n', '\r']).to_string()
        } else if let Ok(v) = std::env::var("AXROSS_PRINTER_PASSWORD") {
            v
        } else {
            return Err(Error::Usage(t!("cli.err.user_needs_password")));
        };
        ctx.auth = Some((user.to_string(), pw));
    }
    Ok(ctx)
}

fn printer_arg(p: &Parsed, store: &Store, ctx: &Ctx) -> Result<PrinterSpec> {
    let name = p.get("printer").ok_or_else(|| Error::Usage(t!("cli.err.printer_needed")))?;
    let _ = ctx;
    let mut spec = resolve(store, name)?;
    if p.flag("allow-plain-ipp") {
        spec.saved.allow_plain_ipp = true;
    }
    Ok(spec)
}

/// Run `f`; a certificate that is not trusted yet is shown and asked about on
/// a terminal. A changed certificate is never asked: it is an error.
fn with_trust<T>(ctx: &Ctx, mut f: impl FnMut(&Ctx) -> Result<T>) -> Result<T> {
    match f(ctx) {
        Err(Error::Trust(TrustError::Unknown(c)))
            if std::io::stdin().is_terminal() && std::io::stderr().is_terminal() && ctx.trust_fingerprint.is_none() =>
        {
            eprintln!("{}", t!("cli.trust.presents", host = c.host.as_str()));
            out::print_cert(&c);
            eprint!("{} ", t!("cli.trust.ask"));
            let _ = std::io::stderr().flush();
            let mut a = String::new();
            std::io::stdin().lock().read_line(&mut a).map_err(Error::from)?;
            if !is_yes(a.trim()) {
                return Err(Error::Trust(TrustError::Unknown(c)));
            }
            let mut c2 = ctx.clone();
            c2.trust_fingerprint = Some(c.sha256.clone());
            f(&c2)
        }
        r => r,
    }
}

/// The answer that confirms a question: "yes", and the word of the language in use.
fn is_yes(a: &str) -> bool {
    let a = a.to_lowercase();
    a == "yes" || a == "si" || a == t!("cli.trust.yes").to_lowercase()
}

fn json_out(v: serde_json::Value) {
    println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
}

pub fn run(argv: &[String]) -> Result<i32> {
    let Some(cmd) = argv.first().map(String::as_str) else {
        print!("{}", crate::help());
        return Ok(0);
    };
    let rest = &argv[1..];
    if rest.iter().any(|a| a == "--help" || a == "-h") {
        print!("{}", crate::help());
        return Ok(0);
    }
    match cmd {
        "-h" | "--help" | "help" => {
            print!("{}", crate::help());
            Ok(0)
        }
        "--version" | "-V" | "version" => {
            println!("axross-printer {}", env!("CARGO_PKG_VERSION"));
            Ok(0)
        }
        // (what the updater runs on a new program before it replaces this one: it starts here)
        "--self-test" => {
            println!(
                "{}",
                axross_printer_update::self_test_answer(
                    axross_printer_update::Product::Cli,
                    axross_printer_update::Version::current()
                )
            );
            Ok(0)
        }
        "update" => crate::update::run(rest),
        "printers" => printers(rest),
        "discover" => discover(rest),
        "add" => add(rest),
        "remove" => {
            let p = parse(rest, &spec![])?;
            let name = p.pos.first().ok_or_else(|| Error::Usage(t!("cli.err.remove_usage")))?;
            if store()?.remove(name)? {
                println!("{}", t!("cli.msg.removed", name = name.as_str()));
                Ok(0)
            } else {
                Err(Error::Usage(t!("upgrade.err.no_printer", name = name.as_str())))
            }
        }
        "info" => info(rest),
        "status" => status(rest),
        "print" => print(rest),
        "jobs" => jobs(rest),
        "cancel" => cancel(rest),
        "identify" => identify(rest),
        "trust" => trust(rest),
        "upgrade" => upgrade(rest),
        "history" => history(rest),
        "gui" => gui(rest),
        o => Err(Error::Usage(t!("cli.err.unknown_command", cmd = o))),
    }
}

/// A connection to a saved printer failed: the next successful one looks
/// for other protocols again.
fn failed(store: &Store, spec: &PrinterSpec, e: &Error) {
    if matches!(e, Error::Unreachable(_) | Error::Timeout(_)) {
        axross_printer_engine::upgrade::note_failure(store, &spec.name);
    }
}

/// After a successful connection: does the same printer speak a better
/// protocol? The answer is an `info:` line on stderr, never a switch (the
/// opt-in setting aside). Cached for a day; a fresh probe is bounded to a
/// few seconds and comes after the job's result is shown.
fn after_connect(spec: &PrinterSpec, ctx: &Ctx, store: &Store, p: &Parsed) {
    use axross_printer_engine::upgrade;
    if p.flag("no-upgrade-check") || p.get("offline").is_some() {
        return;
    }
    let mut c = ctx.clone();
    c.cancel = CancelToken::new();
    let adv = match upgrade::advise(spec, &c, &upgrade::UpgradeOpts::default()) {
        Ok(a) => a,
        Err(e) => {
            log::debug!("the check for other protocols: {e}");
            return;
        }
    };
    let settings = store.load_settings_safe().settings;
    let switched = match upgrade::auto_switch(&c, &spec.name, &adv, &settings) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("info: {}", t!("cli.msg.auto_failed", name = spec.name.as_str(), error = e.to_string()));
            None
        }
    };
    if let Some(new) = switched {
        eprintln!(
            "info: {}",
            t!(
                "cli.msg.switched_auto",
                name = spec.name.as_str(),
                uri = new.uri.as_str(),
                cmd_name = spec.name.as_str()
            )
        );
        return;
    }
    // the setting is on and the certificate is new: the trust flow asks, on a terminal
    if settings.auto_upgrade_ipps
        && let Some(s) = &adv.suggestion
        && s.needs_trust
        && std::io::stdin().is_terminal()
        && std::io::stderr().is_terminal()
    {
        let target = s.target.clone();
        match with_trust(&c, |cc| upgrade::switch(cc, &spec.name, &target)) {
            Ok(new) => {
                eprintln!("info: {}", t!("cli.msg.switched", name = spec.name.as_str(), uri = new.uri.as_str()));
                return;
            }
            Err(e) => eprintln!("info: {}", t!("cli.msg.not_switched", error = e.to_string())),
        }
    }
    for l in upgrade::info_lines(&spec.name, &adv) {
        eprintln!("{l}");
    }
}

fn upgrade(rest: &[String]) -> Result<i32> {
    use axross_printer_engine::upgrade as up;
    let p = parse(
        rest,
        &spec![
            ("to", ' ', true),
            ("check", ' ', false),
            ("revert", ' ', false),
            ("never", ' ', false),
            ("no-probe", ' ', false),
            ("probe", ' ', false),
            ("confirm-other-host", ' ', false),
        ],
    )?;
    let store = store()?;
    let ctx = make_ctx(&p, &store)?;
    let spec = printer_arg(&p, &store, &ctx)?;
    let name = spec.name.clone();
    if store.find(&name)?.is_none() {
        return Err(Error::Usage(t!("cli.err.upgrade_saved")));
    }
    if p.flag("never") {
        up::never(&store, &name)?;
        println!("{name}: {}", t!("cli.msg.never"));
        return Ok(0);
    }
    if p.flag("no-probe") || p.flag("probe") {
        up::set_no_probe(&store, &name, p.flag("no-probe"))?;
        println!("{name}: {}", if p.flag("no-probe") { t!("cli.msg.no_probe") } else { t!("cli.msg.probe_again") });
        return Ok(0);
    }
    if p.flag("revert") {
        let b = up::revert(&store, &name)?;
        println!("{name}: {}", t!("cli.msg.back_to", uri = b.uri.as_str()));
        return Ok(0);
    }
    let saved = store.find(&name)?.unwrap_or_default();
    if saved.no_probe || saved.upgrade_never {
        return Err(Error::Usage(t!(
            "cli.err.marked",
            name = name.as_str(),
            mark = if saved.no_probe { t!("cli.mark.no_probe") } else { t!("cli.mark.never") }
        )));
    }
    let mut opts = up::UpgradeOpts { force: true, ..Default::default() };
    // what discovery knows (UUIDs of the DNS-SD records) helps to prove it is the same printer
    if let Ok(list) = axross_printer_discover::browse(Duration::from_secs(2), &ctx.cancel, |_| {}) {
        opts.hints = list;
    }
    if let Some(fp) = &ctx.trust_fingerprint {
        let hp = spec.uri.host.clone();
        // (the confirmation is for the IPPS endpoint the user names with --to)
        opts.trust =
            Some((format!("{hp}:{}", up::ProbePorts::from_env().ipps.first().copied().unwrap_or(631)), fp.clone()));
    }
    let adv = up::advise(&spec, &ctx, &opts)?;
    let entry = store.load_alt(&name);
    if p.flag("check") || (p.get("to").is_none() && adv.suggestion.is_none()) {
        match &adv.suggestion {
            Some(s) => println!(
                "{}",
                t!(
                    "cli.msg.suggestion",
                    headline = s.headline(),
                    target = s.target.as_str(),
                    proof = if s.proof.is_empty() { t!("upgrade.its_answers") } else { s.proof.clone() }
                )
            ),
            None => println!("{name}: {}", t!("cli.msg.no_better")),
        }
        for n in &adv.notes {
            println!("  {n}");
        }
        if p.get("to").is_none() {
            return Ok(0);
        }
    }
    let want = match p.get("to") {
        None => None,
        Some("ipps") => Some(Scheme::Ipps),
        Some("ipp") => Some(Scheme::Ipp),
        Some("raw" | "socket") => Some(Scheme::Socket),
        Some(x) => return Err(Error::Usage(t!("cli.err.to", v = x))),
    };
    if p.flag("check") {
        return Ok(0);
    }
    let target = match want {
        None => adv.suggestion.as_ref().map(|s| s.target.clone()),
        Some(w) => entry.as_ref().and_then(|e| {
            e.endpoints
                .iter()
                .filter(|x| x.verdict != "different" && PrinterUri::parse(&x.uri).is_ok_and(|u| u.scheme == w))
                .min_by_key(|x| (x.verdict != "same", PrinterUri::parse(&x.uri).map(|u| u.port).unwrap_or(0)))
                .map(|x| x.uri.clone())
        }),
    };
    let Some(target) = target else {
        return Err(Error::Unsupported(match want {
            Some(w) => t!("cli.err.no_answer_as", name = name.as_str(), proto = w.badge()),
            None => t!("cli.err.nothing_to_switch"),
        }));
    };
    if want == Some(Scheme::Ipp) && !saved.allow_plain_ipp && saved.parsed_uri().map(|u| u.scheme) != Ok(Scheme::Ipp) {
        return Err(Error::Usage(t!("cli.err.plain_ipp")));
    }
    let so = up::SwitchOpts { confirm_other_host: p.flag("confirm-other-host") };
    let new = with_trust(&ctx, |c| up::switch_with(c, &name, &target, so))?;
    println!("{name}: {}", t!("cli.msg.now", uri = new.uri.as_str(), name = name.as_str()));
    Ok(0)
}

fn printers(rest: &[String]) -> Result<i32> {
    let p = parse(rest, &spec![])?;
    let s = store()?;
    let c = s.load()?;
    if p.flag("json") {
        json_out(json!(c.printers.iter().map(|x| json!({"name": x.name, "uri": x.uri, "language": x.language.map(|l| l.name()), "dpi": x.dpi, "color": x.color, "duplex": x.duplex, "paper": x.paper, "pjl": x.pjl, "plain_ipp": x.allow_plain_ipp})).collect::<Vec<_>>()));
        return Ok(0);
    }
    if c.printers.is_empty() {
        println!("{}", t!("cli.msg.no_printers"));
    }
    for x in &c.printers {
        println!(
            "{:<20} {:<44} {}",
            x.name,
            x.uri,
            x.language.map(|l| l.name()).unwrap_or(
                if x.parsed_uri().map(|u| matches!(u.scheme, Scheme::Ipp | Scheme::Ipps)).unwrap_or(false) {
                    "(from the printer)"
                } else {
                    "(not set)"
                }
            )
        );
    }
    Ok(0)
}

fn discover(rest: &[String]) -> Result<i32> {
    let p = parse(rest, &spec![("subnet", ' ', true), ("usb", ' ', false)])?;
    let secs = p.num("timeout")?.unwrap_or(4).clamp(1, 60);
    let cancel = CancelToken::new();
    let json = p.flag("json");
    let mut out_json = Vec::new();
    if !p.flag("usb") || p.get("subnet").is_some() {
        if !json {
            eprintln!("{}", t!("cli.msg.looking", secs = secs));
        }
        match axross_printer_discover::browse(Duration::from_secs(secs), &cancel, |_| {}) {
            Ok(list) => {
                for d in &list {
                    if json {
                        out_json.push(json!({"name": d.name, "model": d.make_model, "uris": d.uris.iter().map(|u| u.to_string()).collect::<Vec<_>>(), "languages": d.languages.iter().map(|l| l.name()).collect::<Vec<_>>(), "color": d.color, "duplex": d.duplex, "off_network": d.off_network}));
                    } else {
                        println!(
                            "{}  {}",
                            d.name,
                            if d.make_model.is_empty() { String::new() } else { format!("({})", d.make_model) }
                        );
                        if d.off_network {
                            println!("    {}", t!("cli.msg.global_ipv6"));
                        }
                        for u in &d.uris {
                            println!("    {u}");
                        }
                    }
                }
                if list.is_empty() && !json {
                    println!("{}", t!("cli.msg.none_mdns"));
                }
            }
            Err(e) => eprintln!("{e}"),
        }
    }
    if let Some(cidr) = p.get("subnet") {
        if !json {
            eprintln!("{}", t!("cli.msg.probing", cidr = cidr));
        }
        let found = axross_printer_discover::probe::probe(cidr, &cancel, Duration::from_secs(60), |_| {})?;
        for o in &found {
            let mut ports = Vec::new();
            if o.ipp {
                ports.push("ipp 631");
            }
            if o.raw {
                ports.push("raw 9100");
            }
            if o.lpd {
                ports.push("lpd 515");
            }
            if json {
                out_json.push(json!({"ip": o.ip.to_string(), "ports": ports}));
            } else {
                println!("{}  {}", o.ip, ports.join(", "));
            }
        }
    }
    if p.flag("usb") {
        let list = axross_printer_usb::list();
        for (i, u) in list.iter().enumerate() {
            if json {
                out_json.push(json!({"usb": i + 1, "make": u.make, "model": u.model, "serial": u.serial, "languages": u.languages.iter().map(|l| l.name()).collect::<Vec<_>>(), "uri": u.uri().to_string()}));
            } else {
                println!(
                    "usb {}  {} {}  {}  [{}]",
                    i + 1,
                    u.make,
                    u.model,
                    u.serial,
                    u.languages.iter().map(|l| l.name()).collect::<Vec<_>>().join(",")
                );
            }
        }
        if list.is_empty() && !json {
            println!("{}", t!("cli.msg.no_usb"));
        }
    }
    if json {
        json_out(json!(out_json));
    }
    Ok(0)
}

fn add(rest: &[String]) -> Result<i32> {
    let p = parse(
        rest,
        &spec![
            ("language", ' ', true),
            ("queue", ' ', true),
            ("dpi", ' ', true),
            ("paper", ' ', true),
            ("mono", ' ', false),
            ("duplex", ' ', false),
            ("pjl", ' ', false),
            ("no-pjl", ' ', false),
            ("no-snmp", ' ', false),
            ("no-probe", ' ', false),
            ("as-is", ' ', false),
            ("render", ' ', false),
            ("no-check", ' ', false),
            ("usb", ' ', false),
        ],
    )?;
    let store = store()?;
    let ctx = make_ctx(&p, &store)?;
    let name = p.pos.first().ok_or_else(|| Error::Usage(t!("cli.err.add_usage")))?;
    valid_name(name)?;
    let mut uri = if p.flag("usb") {
        let list = axross_printer_usb::list();
        let want: usize = p.pos.get(1).and_then(|s| s.parse().ok()).unwrap_or(1);
        let u = list.get(want.saturating_sub(1)).ok_or_else(|| Error::Usage(t!("cli.err.no_usb")))?;
        u.uri()
    } else {
        PrinterUri::parse(p.pos.get(1).ok_or_else(|| Error::Usage(t!("cli.err.add_address")))?)?
    };
    if let Some(q) = p.get("queue") {
        uri.path = q.to_string();
    }
    let mut saved = SavedPrinter {
        name: name.clone(),
        uri: uri.to_string(),
        language: match p.get("language") {
            Some(l) => Some(Language::from_name(l).ok_or_else(|| Error::Usage(t!("cli.err.language", v = l)))?),
            None => None,
        },
        dpi: p.num("dpi")?.map(|d| d as u32),
        color: !p.flag("mono"),
        duplex: p.flag("duplex"),
        paper: p.get("paper").map(str::to_string),
        allow_plain_ipp: p.flag("allow-plain-ipp"),
        pjl: p.flag("pjl"),
        as_is: if p.flag("as-is") {
            Some(true)
        } else if p.flag("render") {
            Some(false)
        } else {
            None
        },
        snmp: !p.flag("no-snmp"),
        no_probe: p.flag("no-probe"),
        upgrade_never: false,
        fallback: None,
    };
    if uri.scheme == Scheme::Ipp {
        if !saved.allow_plain_ipp {
            return Err(Error::Usage(t!("cli.err.ipp_plain")));
        }
        eprintln!("{}", t!("cli.msg.plain_warning", name = name.as_str()));
    }
    let spec = PrinterSpec { name: name.clone(), uri: uri.clone(), saved: saved.clone() };
    let mut reached = false;
    // what the printer says it speaks
    if !p.flag("no-check") {
        let info = with_trust(&ctx, |c| axross_printer_engine::probe_printer(&spec, c));
        match info {
            Ok(info) => {
                reached = true;
                if !info.caps.make_model.is_empty() {
                    println!("{}", info.caps.make_model);
                }
                if saved.language.is_none() && !matches!(uri.scheme, Scheme::Ipp | Scheme::Ipps) {
                    let probed: Vec<Language> = info.languages.iter().map(|(l, _)| *l).collect();
                    let pick = [
                        Language::Pclxl,
                        Language::PostScript,
                        Language::Pcl,
                        Language::Pdf,
                        Language::Pwg,
                        Language::Urf,
                    ]
                    .into_iter()
                    .find(|l| probed.contains(l));
                    match pick {
                        Some(l) => {
                            let src = info.languages.iter().find(|(x, _)| *x == l).map(|(_, s)| *s).unwrap_or("");
                            println!(
                                "{}",
                                t!(
                                    "cli.msg.language",
                                    lang = l.to_string(),
                                    src = src,
                                    speaks = probed.iter().map(|l| l.name()).collect::<Vec<_>>().join(", ")
                                )
                            );
                            saved.language = Some(l);
                            saved.pjl = saved.pjl || info.languages.iter().any(|(_, s)| *s == "pjl");
                        }
                        None => return Err(Error::Unsupported(t!("cli.err.no_language_reported"))),
                    }
                }
            }
            Err(e @ Error::Trust(_)) => return Err(e),
            Err(e) => {
                if saved.language.is_none() && !matches!(uri.scheme, Scheme::Ipp | Scheme::Ipps) {
                    return Err(Error::Unsupported(t!("cli.err.cannot_ask", error = e.to_string())));
                }
                eprintln!("{}", t!("cli.msg.saved_anyway", error = e.to_string()));
            }
        }
    } else if saved.language.is_none() && !matches!(uri.scheme, Scheme::Ipp | Scheme::Ipps) {
        return Err(Error::Usage(t!("cli.err.need_language")));
    }
    if matches!(saved.language, Some(Language::Pclxl | Language::Pcl)) && !p.flag("no-pjl") {
        saved.pjl = true;
    }
    if p.flag("no-pjl") {
        saved.pjl = false;
    }
    store.upsert(saved.clone())?;
    println!(
        "{}",
        t!(
            "cli.msg.saved",
            name = name.as_str(),
            uri = saved.uri.as_str(),
            lang = saved
                .language
                .map(|l| format!("  {}", t!("cli.msg.saved_lang", lang = l.to_string())))
                .unwrap_or_default()
        )
    );
    if reached && let Ok(s) = resolve(&store, name) {
        after_connect(&s, &ctx, &store, &p);
    }
    Ok(0)
}

fn info(rest: &[String]) -> Result<i32> {
    let p = parse(rest, &spec![])?;
    let store = store()?;
    let ctx = make_ctx(&p, &store)?;
    let spec = printer_arg(&p, &store, &ctx)?;
    let info = with_trust(&ctx, |c| axross_printer_engine::probe_printer(&spec, c))
        .inspect_err(|e| failed(&store, &spec, e))?;
    if p.flag("json") {
        json_out(json!({
            "name": spec.name, "uri": spec.uri.to_string(),
            "caps": serde_json::to_value(&info.caps).unwrap_or_default(),
            "status": serde_json::to_value(&info.status).unwrap_or_default(),
            "languages": info.languages.iter().map(|(l, s)| json!({"language": l.name(), "source": s})).collect::<Vec<_>>(),
            "notes": info.notes,
        }));
        return Ok(0);
    }
    println!("{}  {}", spec.name, spec.uri);
    out::print_caps(&info.caps);
    if !info.languages.is_empty() {
        println!(
            "{}",
            out::field(
                &t!("cli.label.speaks"),
                &info.languages.iter().map(|(l, s)| format!("{l} ({s})")).collect::<Vec<_>>().join(", ")
            )
        );
    }
    out::print_status(&info.status);
    for n in &info.notes {
        println!("{}", out::field(&t!("cli.label.note"), n));
    }
    after_connect(&spec, &ctx, &store, &p);
    Ok(0)
}

fn status(rest: &[String]) -> Result<i32> {
    let p = parse(rest, &spec![])?;
    let store = store()?;
    let ctx = make_ctx(&p, &store)?;
    let spec = printer_arg(&p, &store, &ctx)?;
    let st = with_trust(&ctx, |c| axross_printer_engine::printer_status(&spec, c))
        .inspect_err(|e| failed(&store, &spec, e))?;
    if p.flag("json") {
        json_out(serde_json::to_value(&st).unwrap_or_default());
    } else {
        out::print_status(&st);
    }
    after_connect(&spec, &ctx, &store, &p);
    Ok(0)
}

fn opts_of(p: &Parsed) -> Result<JobOptions> {
    let mut o = JobOptions::default();
    if let Some(n) = p.num("copies")? {
        o.copies = n.min(100_000) as u32;
    }
    if let Some(d) = p.get("duplex") {
        o.duplex = Duplex::parse(d)?;
    }
    o.media = p.get("media").map(str::to_string);
    o.color = if p.flag("color") {
        Color::Color
    } else if p.flag("gray") {
        Color::Gray
    } else if p.flag("mono") {
        Color::Mono
    } else {
        Color::Auto
    };
    if let Some(q) = p.get("quality") {
        o.quality = Quality::parse(q)?;
    }
    if let Some(r) = p.get("pages") {
        o.ranges = PageRanges::parse(r)?;
    }
    o.orientation = match p.get("orientation") {
        None | Some("auto") => Orientation::Auto,
        Some("portrait") => Orientation::Portrait,
        Some("landscape") => Orientation::Landscape,
        Some(x) => return Err(Error::Usage(t!("cli.err.orientation", v = x))),
    };
    if let Some(s) = p.get("scale") {
        o.scaling = Scaling::parse(s)?;
    }
    o.dpi = p.num("dpi")?.map(|d| d as u32);
    o.title = p.get("title").map(str::to_string);
    o.hide_name = p.flag("hide-name");
    o.format = match p.get("format") {
        None | Some("auto") => None,
        Some(f) => Some(Language::from_name(f).ok_or_else(|| Error::Usage(t!("cli.err.format", v = f)))?),
    };
    o.validate()?;
    Ok(o)
}

fn print(rest: &[String]) -> Result<i32> {
    let p = parse(
        rest,
        &spec![
            ("copies", 'n', true),
            ("duplex", ' ', true),
            ("media", ' ', true),
            ("color", ' ', false),
            ("gray", ' ', false),
            ("mono", ' ', false),
            ("quality", ' ', true),
            ("pages", ' ', true),
            ("orientation", ' ', true),
            ("scale", ' ', true),
            ("dpi", ' ', true),
            ("format", ' ', true),
            ("title", ' ', true),
            ("hide-name", ' ', false),
            ("dry-run", ' ', false),
            ("save", ' ', true),
            ("offline", ' ', true),
            ("wait", ' ', false),
            ("as-is", ' ', false),
            ("raw-file", ' ', false),
            ("pjl-wrap", ' ', false),
            ("render", ' ', false),
            ("continue-on-error", ' ', false),
            ("stop-on-error", ' ', false),
        ],
    )?;
    if p.flag("continue-on-error") && p.flag("stop-on-error") {
        return Err(Error::Usage(t!("cli.err.continue_vs_stop")));
    }
    let stop_on_error = p.flag("stop-on-error");
    if p.pos.is_empty() {
        return Err(Error::Usage(t!("cli.err.print_usage")));
    }
    let mut opts = opts_of(&p)?;
    opts.as_is = p.flag("as-is") || p.flag("raw-file");
    opts.pjl_wrap = p.flag("pjl-wrap");
    if opts.pjl_wrap && !opts.as_is {
        return Err(Error::Usage(t!("cli.err.pjl_wrap")));
    }
    if opts.as_is && p.flag("render") {
        return Err(Error::Usage(t!("cli.err.asis_vs_render")));
    }
    let store = store()?;
    let ctx = make_ctx(&p, &store)?;
    let json = p.flag("json");
    let spec = if let Some(l) = p.get("offline") {
        let lang = Language::from_name(l).ok_or_else(|| Error::Usage(t!("cli.err.offline_lang")))?;
        let uri = PrinterUri::parse("socket://offline.invalid")?;
        let saved = SavedPrinter {
            name: "offline".into(),
            uri: uri.to_string(),
            language: Some(lang),
            color: true,
            duplex: true,
            paper: None,
            ..Default::default()
        };
        PrinterSpec { name: "offline".into(), uri, saved }
    } else {
        printer_arg(&p, &store, &ctx)?
    };
    // "send files as they are when possible" (the setting, or the printer's own
    // choice); --render turns it off for this run, --as-is forces it
    if !opts.as_is && !p.flag("render") {
        opts.as_is_when_possible =
            axross_printer_engine::plan::as_is_preferred(&store.load_settings_safe().settings, &spec.saved);
    }
    let opts = opts;
    let save = p.get("save");
    if save.is_some() && p.pos.len() > 1 {
        return Err(Error::Usage(t!("cli.err.save_one")));
    }
    let dry = p.flag("dry-run") || save.is_some() || p.get("offline").is_some();
    if p.get("offline").is_some() && save.is_none() && !p.flag("dry-run") {
        return Err(Error::Usage(t!("cli.err.offline_needs")));
    }
    let mut code = 0;
    let (mut ok, mut failed) = (0usize, 0usize);
    let mut tried = 0usize;
    // several files with --json: ONE array at the end (one file: one object, as before)
    let batch_json = json && p.pos.len() > 1;
    let mut json_items: Vec<serde_json::Value> = Vec::new();
    for file in &p.pos {
        if stop_on_error && failed > 0 {
            break;
        }
        tried += 1;
        let mut warnings: Vec<String> = Vec::new();
        let mut quiet_events = |e: Event| {
            if let Event::ScanWarning(w) = &e {
                let line = w.line();
                if !warnings.contains(&line) {
                    if !json {
                        eprintln!("{}: {file}: {line}", t!("cli.msg.warning"));
                    }
                    warnings.push(line);
                }
                return;
            }
            if !json {
                match e {
                    Event::Info(m) => eprintln!("{m}"),
                    Event::Rendering { done, total } => {
                        eprint!("\r{}  ", t!("cli.msg.rendering", done = done, total = total))
                    }
                    Event::Sending { sent, total } if total > 0 && sent == total => {
                        eprintln!("\r{}  ", t!("cli.msg.sent_file", file = file.as_str(), bytes = total))
                    }
                    _ => {}
                }
            }
        };
        let r = with_trust(&ctx, |c| {
            if dry {
                // plan and convert; nothing is sent
                let caps = if spec.is_ipp() { Some(spec.with_ipp(c, |cl| cl.capabilities())?.0) } else { None };
                let prep = run::prepare(&spec, caps.as_ref(), file, &opts, c, &mut quiet_events)?;
                if let Some(path) = save {
                    std::fs::write(path, &prep.payload[..]).map_err(|e| Error::Local(format!("{path}: {e}")))?;
                }
                // Validate-Job: would the printer take it?
                let mut validated = None;
                if p.flag("dry-run") && spec.is_ipp() {
                    let attrs = axross_printer_ipp::job_attributes(&opts, caps.as_ref(), prep.plan.ranges_by_printer);
                    validated = Some(
                        spec.with_ipp(c, |cl| cl.validate_job(attrs, prep.plan.language.mime(), "dry-run"))
                            .map(|_| t!("cli.msg.validate_ok"))
                            .unwrap_or_else(|e| t!("cli.msg.validate_refused", error = e.to_string())),
                    );
                }
                Ok((
                    prep.plan.clone(),
                    prep.payload.len() as u64,
                    prep.payload.len() as u64,
                    prep.pages,
                    None,
                    None,
                    validated,
                ))
            } else {
                let r = run::print_file(&spec, file, &opts, c, p.flag("wait"), &mut quiet_events)?;
                Ok((r.plan.clone(), r.bytes, r.payload_bytes, r.pages, r.job_id, r.final_state, None))
            }
        });
        eprintln!();
        match r {
            Ok((plan, bytes, payload_bytes, pages, job_id, state, validated)) => {
                ok += 1;
                if json {
                    let item = json!({"file": file, "language": plan.language.name(), "mode": format!("{:?}", plan.mode), "dpi": plan.dpi, "bytes": bytes, "payload_bytes": payload_bytes, "pages": pages, "job_id": job_id, "state": state.map(|s| s.name()), "validate": validated, "notes": plan.notes, "as_is": plan.mode == axross_printer_engine::Mode::AsIs, "warnings": plan.warnings, "scan_warnings": warnings, "dry_run": dry});
                    if batch_json {
                        json_items.push(item);
                    } else {
                        json_out(item);
                    }
                } else {
                    println!("{file}: {}", plan.describe());
                    for n in &plan.notes {
                        println!("  {}", t!("cli.msg.note", note = n.as_str()));
                    }
                    if !warnings.is_empty() {
                        println!(
                            "  {}",
                            t!(
                                "cli.msg.scan_warnings",
                                count = warnings.len(),
                                what = if dry { t!("cli.msg.nothing_sent") } else { t!("cli.msg.file_sent") }
                            )
                        );
                    }
                    if dry {
                        println!(
                            "  {}{}",
                            t!("cli.msg.dry_summary", bytes = bytes, pages = t!("cli.msg.pages", count = pages)),
                            save.map(|s| format!(", {}", t!("cli.msg.written_to", path = s))).unwrap_or_default()
                        );
                        if let Some(v) = validated {
                            println!("  Validate-Job: {v}");
                        }
                    } else {
                        println!(
                            "  {}{}{}{}",
                            t!("cli.msg.sent_bytes", bytes = bytes),
                            if payload_bytes != bytes {
                                format!(" ({})", t!("cli.msg.pjl_split", file = payload_bytes))
                            } else {
                                String::new()
                            },
                            job_id.map(|j| format!(", {}", t!("cli.msg.job", id = j))).unwrap_or_default(),
                            state.map(|s| format!(", {}", out::job_state_name(s))).unwrap_or_default()
                        );
                    }
                }
            }
            Err(e) => {
                failed += 1;
                self::failed(&store, &spec, &e);
                if batch_json {
                    json_items.push(json!({"file": file, "error": e.to_string(), "exit_code": e.exit_code()}));
                } else {
                    out::error(&e);
                }
                code = code.max(e.exit_code());
            }
        }
    }
    // Several files: a per-file result above, one summary, and an exit code that
    // says only whether everything went (0), or something did not (1). One
    // file keeps the specific code of what went wrong.
    if batch_json {
        json_out(serde_json::Value::Array(json_items));
    }
    if p.pos.len() > 1 {
        if !json {
            let not_tried = p.pos.len() - tried;
            eprintln!(
                "{}{}",
                if dry {
                    t!("cli.msg.summary_checked", ok = ok, total = p.pos.len(), failed = failed)
                } else {
                    t!("cli.msg.summary_printed", ok = ok, total = p.pos.len(), failed = failed)
                },
                if not_tried > 0 { format!(", {}", t!("cli.msg.not_tried", count = not_tried)) } else { String::new() }
            );
        }
        code = if failed > 0 { 1 } else { 0 };
    }
    if ok > 0 && !dry {
        // (after the job is done and its result is shown: never before, never instead)
        after_connect(&spec, &ctx, &store, &p);
    }
    Ok(code)
}

fn jobs(rest: &[String]) -> Result<i32> {
    let p = parse(rest, &spec![("all", ' ', false)])?;
    let store = store()?;
    let ctx = make_ctx(&p, &store)?;
    let spec = printer_arg(&p, &store, &ctx)?;
    let list = with_trust(&ctx, |c| axross_printer_engine::jobs(&spec, c, p.flag("all")))?;
    if p.flag("json") {
        json_out(serde_json::to_value(&list).unwrap_or_default());
    } else if list.is_empty() {
        println!("{}", t!("cli.msg.no_jobs"));
    } else {
        for j in &list {
            println!("{}", out::job_line(j));
        }
    }
    Ok(0)
}

fn cancel(rest: &[String]) -> Result<i32> {
    let p = parse(rest, &spec![])?;
    let store = store()?;
    let ctx = make_ctx(&p, &store)?;
    let spec = printer_arg(&p, &store, &ctx)?;
    let id: u32 = p.pos.first().and_then(|s| s.parse().ok()).ok_or_else(|| Error::Usage(t!("cli.err.cancel_usage")))?;
    with_trust(&ctx, |c| axross_printer_engine::cancel_job(&spec, c, id))?;
    println!("{}", t!("cli.msg.job_cancelled", id = id));
    Ok(0)
}

fn identify(rest: &[String]) -> Result<i32> {
    let p = parse(rest, &spec![])?;
    let store = store()?;
    let ctx = make_ctx(&p, &store)?;
    let spec = printer_arg(&p, &store, &ctx)?;
    with_trust(&ctx, |c| axross_printer_engine::identify(&spec, c))?;
    println!("{}", t!("cli.msg.identified", name = spec.name.as_str()));
    Ok(0)
}

fn trust(rest: &[String]) -> Result<i32> {
    let p = parse(rest, &spec![("remove", ' ', false)])?;
    let store = store()?;
    let ctx = make_ctx(&p, &store)?;
    let spec = printer_arg(&p, &store, &ctx)?;
    let hp = spec.uri.authority();
    if p.flag("remove") {
        store.remove_pin(&hp)?;
        println!("{}", t!("cli.msg.pin_removed", host = hp.as_str()));
        return Ok(0);
    }
    match store.pin(&hp)? {
        Some(fp) => {
            println!("{hp}: {}", t!("cli.msg.pinned", fp = axross_printer_core::error::fingerprint_display(&fp)))
        }
        None => println!("{hp}: {}", t!("cli.msg.no_pin")),
    }
    Ok(0)
}

fn history(rest: &[String]) -> Result<i32> {
    let p = parse(rest, &spec![("clear", ' ', false)])?;
    let store = store()?;
    if p.flag("clear") {
        axross_printer_engine::history::clear(&store);
        println!("{}", t!("cli.msg.history_cleared"));
        return Ok(0);
    }
    let h = axross_printer_engine::history::load(&store);
    if p.flag("json") {
        json_out(serde_json::to_value(&h).unwrap_or_default());
    } else {
        for e in &h {
            println!(
                "{}  {:<14} {:<30} {}  {}",
                e.time,
                e.printer,
                e.name,
                t!("cli.msg.pages", count = e.pages),
                if e.result == "sent" { t!("history.sent") } else { e.result.clone() }
            );
        }
        if h.is_empty() {
            println!("{}", t!("cli.msg.no_jobs_yet"));
        }
    }
    Ok(0)
}

fn gui(rest: &[String]) -> Result<i32> {
    let exe = std::env::current_exe().ok().and_then(|e| {
        e.parent().map(|d| d.join(if cfg!(windows) { "axross-printer-gui.exe" } else { "axross-printer-gui" }))
    });
    let target = match exe {
        Some(p) if p.exists() => p,
        _ => std::path::PathBuf::from("axross-printer-gui"),
    };
    let mut c = std::process::Command::new(&target);
    c.args(rest);
    let st = c.status().map_err(|e| {
        Error::Local(t!("cli.err.cannot_start", path = target.display().to_string(), error = e.to_string()))
    })?;
    Ok(st.code().unwrap_or(1))
}
