//! Looking for a better protocol of the same printer (docs/DESIGN.md 2.7).
//!
//! After a successful connection the tool checks, on a worker and within a
//! small time budget, whether the same device also speaks another protocol
//! that would serve better: IPPS (631, then 443 with `/ipp/print`), plain
//! IPP (631), raw 9100 (PJL only when the profile says the printer speaks
//! PJL) and LPD (515, connect only, no job). An endpoint is suggested only
//! when it is proven to be the same device: by the printer-uuid, the DNS-SD
//! UUID, the serial number or the MAC address, never by the address alone.
//! The answer is a suggestion; nothing is switched without the user (or the
//! opt-in setting), and a certificate seen for the first time is confirmed
//! through the existing trust flow.

use crate::ctx::{Ctx, PrinterSpec};
use axross_printer_core::store::{AltEndpoint, AltEntry, SavedPrinter, Settings, Store, now_secs};
use axross_printer_core::{CancelToken, Deadline, Error, PrinterUri, Result, Scheme};
use axross_printer_discover::Discovered;
use axross_printer_raw::pjl::Query;
use std::time::Duration;

/// A cached answer is used for this long (at most once a day).
pub const RECHECK_SECS: u64 = 24 * 3600;
/// "Not now" hides one suggestion for this long.
pub const SNOOZE_SECS: u64 = 7 * 24 * 3600;
/// The wall-clock budget of one probe (the endpoints are asked at the same time).
pub const PROBE_BUDGET: Duration = Duration::from_secs(5);
/// Most endpoints one probe asks.
const MAX_ENDPOINTS: usize = 8;

/// Where the other protocols are looked for. The defaults are the standard
/// ports; the tests (and `AXROSS_PRINTER_PROBE_PORTS`, for tests) move them
/// onto loopback listeners.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProbePorts {
    /// IPPS, in this order (path `/ipp/print`, or the printer's own).
    pub ipps: Vec<u16>,
    /// Plain IPP (read-only: identity and features, never a document).
    pub ipp: u16,
    pub raw: u16,
    pub lpd: u16,
    pub snmp: u16,
}

impl Default for ProbePorts {
    fn default() -> ProbePorts {
        ProbePorts { ipps: vec![631, 443], ipp: 631, raw: 9100, lpd: 515, snmp: 161 }
    }
}

impl ProbePorts {
    /// `ipps=631,443;ipp=631;raw=9100;lpd=515;snmp=161` (keys may be left out).
    pub fn parse(s: &str) -> Option<ProbePorts> {
        let mut p = ProbePorts::default();
        for part in s.split(';').map(str::trim).filter(|x| !x.is_empty()) {
            let (k, v) = part.split_once('=')?;
            let nums: Option<Vec<u16>> =
                v.split(',').map(|n| n.trim().parse::<u16>().ok().filter(|n| *n > 0)).collect();
            let nums = nums?;
            match k.trim() {
                "ipps" => p.ipps = nums,
                "ipp" => p.ipp = *nums.first()?,
                "raw" => p.raw = *nums.first()?,
                "lpd" => p.lpd = *nums.first()?,
                "snmp" => p.snmp = *nums.first()?,
                _ => return None,
            }
        }
        p.ipps.truncate(3);
        Some(p)
    }

    pub fn from_env() -> ProbePorts {
        std::env::var("AXROSS_PRINTER_PROBE_PORTS").ok().and_then(|s| ProbePorts::parse(&s)).unwrap_or_default()
    }
}

/// What one run of the probe is given besides the printer.
#[derive(Clone, Debug)]
pub struct UpgradeOpts {
    pub ports: ProbePorts,
    /// DNS-SD records already known from discovery.
    pub hints: Vec<Discovered>,
    /// Probe even when the cached answer is fresh.
    pub force: bool,
    /// The user confirmed this certificate (`host:port`, sha256 hex) for the
    /// probe; it is used to read the identity, never pinned by the probe.
    pub trust: Option<(String, String)>,
    /// The time budget of one probe.
    pub budget: Duration,
}

impl Default for UpgradeOpts {
    fn default() -> UpgradeOpts {
        UpgradeOpts {
            ports: ProbePorts::from_env(),
            hints: Vec::new(),
            force: false,
            trust: None,
            budget: PROBE_BUDGET,
        }
    }
}

// ---------------------------------------------------------------- identity

/// What says which device this is. Empty: not known.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Identity {
    pub uuid: String,
    pub serial: String,
    /// Twelve lowercase hex digits.
    pub mac: String,
}

pub fn norm_uuid(s: &str) -> String {
    let t = s.trim().to_ascii_lowercase();
    let t = t.strip_prefix("urn:uuid:").unwrap_or(&t);
    let t = t.trim_matches(|c| c == '{' || c == '}');
    if t.len() >= 16
        && t.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
        && t.bytes().any(|b| b != b'0' && b != b'-')
    {
        t.to_string()
    } else {
        String::new()
    }
}

pub fn norm_serial(s: &str) -> String {
    let t: String = s.trim().chars().filter(|c| c.is_ascii_graphic()).collect::<String>().to_ascii_uppercase();
    // placeholders some firmware reports are no identifier
    if t.len() < 4
        || t.chars().all(|c| c == '0' || c == '-' || c == '.')
        || matches!(t.as_str(), "NA" | "N/A" | "UNKNOWN" | "NONE")
    {
        String::new()
    } else {
        t
    }
}

pub fn norm_mac(s: &str) -> String {
    let t: String = s.chars().filter(|c| c.is_ascii_hexdigit()).collect::<String>().to_ascii_lowercase();
    if t.len() == 12 && t != "000000000000" && t != "ffffffffffff" { t } else { String::new() }
}

/// How two identities relate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Proven: the first kind that agrees (`uuid`, `serial`, `mac`).
    Same(String),
    /// An identifier both sides have differs.
    Different,
    /// Nothing to compare.
    Unknown,
}

impl Identity {
    pub fn is_empty(&self) -> bool {
        self.uuid.is_empty() && self.serial.is_empty() && self.mac.is_empty()
    }

    /// Both sides' identifiers of one kind must agree; one kind that differs
    /// is a veto; no kind in common is "unknown" (never a guess).
    pub fn compare(&self, o: &Identity) -> Verdict {
        let mut same: Option<&str> = None;
        for (kind, a, b) in
            [("uuid", &self.uuid, &o.uuid), ("serial", &self.serial, &o.serial), ("mac", &self.mac, &o.mac)]
        {
            if a.is_empty() || b.is_empty() {
                continue;
            }
            if a == b {
                same.get_or_insert(kind);
            } else {
                return Verdict::Different;
            }
        }
        match same {
            Some(k) => Verdict::Same(k.to_string()),
            None => Verdict::Unknown,
        }
    }

    fn fill_from(&mut self, o: &Identity) {
        for (a, b) in [(&mut self.uuid, &o.uuid), (&mut self.serial, &o.serial), (&mut self.mac, &o.mac)] {
            if a.is_empty() {
                *a = b.clone();
            }
        }
    }
}

/// The serial number a PJL `INFO ID` answer carries, when it carries one
/// (`SN:`, `SERIAL=`, `SERIALNUMBER=`); most printers say only the model.
pub fn pjl_serial(lines: &[String]) -> String {
    for l in lines {
        let up = l.to_ascii_uppercase();
        for key in ["SERIALNUMBER", "SERIAL NUMBER", "SERIAL", "SN"] {
            // the key is a word of its own: `SNAPSHOT 1234` does not carry a serial number
            let mut from = 0;
            while let Some(off) = up[from..].find(key) {
                let i = from + off;
                from = i + key.len();
                let before_ok = i == 0 || !up.as_bytes()[i - 1].is_ascii_alphanumeric();
                let after = up.as_bytes().get(i + key.len()).copied();
                let after_ok = after.is_none_or(|c| matches!(c, b'=' | b':' | b' ' | b'\t'));
                if !(before_ok && after_ok) {
                    continue;
                }
                let rest = &l[i + key.len()..];
                let rest = rest.trim_start_matches(['=', ':', ' ', '\t']);
                let v: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
                let n = norm_serial(&v);
                if !n.is_empty() {
                    return n;
                }
            }
        }
    }
    String::new()
}

fn ipp_identity(caps: &axross_printer_core::Capabilities) -> Identity {
    Identity {
        uuid: norm_uuid(&caps.uuid),
        serial: norm_serial(&axross_printer_usb::DeviceId::parse(&caps.device_id).sn),
        mac: String::new(),
    }
}

// ---------------------------------------------------------------- endpoints

/// Better is higher. USB is a separate question (never ranked against the network).
pub fn rank(s: Scheme) -> u8 {
    match s {
        Scheme::Ipps => 4,
        Scheme::Ipp => 3,
        Scheme::Socket => 2,
        Scheme::Lpd => 1,
        Scheme::Usb => 0,
    }
}

#[derive(Clone, Debug)]
struct Endpoint {
    uri: PrinterUri,
    open: bool,
    identity: Identity,
    needs_trust: bool,
    cert: String,
    features: Vec<String>,
    note: String,
    verdict: Verdict,
}

impl Endpoint {
    fn closed(uri: PrinterUri) -> Endpoint {
        Endpoint {
            uri,
            open: false,
            identity: Identity::default(),
            needs_trust: false,
            cert: String::new(),
            features: Vec::new(),
            note: String::new(),
            verdict: Verdict::Unknown,
        }
    }
}

fn mk_uri(scheme: Scheme, host: &str, port: u16, path: &str) -> PrinterUri {
    PrinterUri { scheme, host: host.to_string(), port, path: path.to_string(), serial: None, device: None }
}

/// A host name as compared for "the same host" (case and a `.local` suffix do not count).
fn host_key(h: &str) -> String {
    h.to_ascii_lowercase().trim_end_matches('.').trim_end_matches(".local").to_string()
}

fn same_endpoint(a: &PrinterUri, b: &PrinterUri) -> bool {
    a.scheme == b.scheme && a.port == b.port && a.host.eq_ignore_ascii_case(&b.host)
}

/// A record of discovery that names this endpoint (by address or host name).
fn hint_for<'a>(hints: &'a [Discovered], u: &PrinterUri) -> Option<&'a Discovered> {
    let h = u.host.to_ascii_lowercase();
    let h = h.trim_end_matches(".local");
    hints.iter().find(|d| {
        d.uris.iter().any(|x| {
            x.scheme == u.scheme && x.port == u.port && {
                let xh = x.host.to_ascii_lowercase();
                xh.trim_end_matches(".local") == h
            }
        }) || (d.uris.iter().any(|x| x.scheme == u.scheme && x.port == u.port)
            && d.host.to_ascii_lowercase().trim_end_matches(".local") == h)
    })
}

/// A probe context: short budget, never the user's credentials, only the
/// certificate confirmation meant for this very endpoint.
fn probe_ctx(ctx: &Ctx, opts: &UpgradeOpts, u: &PrinterUri) -> Ctx {
    let mut c = ctx.clone();
    c.timeout = Duration::from_secs(3);
    c.auth = None;
    c.insecure_tls = false;
    c.replace_pin = false;
    c.trust_fingerprint =
        opts.trust.as_ref().filter(|(hp, _)| hp.eq_ignore_ascii_case(&u.authority())).map(|(_, fp)| fp.clone());
    c
}

fn features_of(caps: &axross_printer_core::Capabilities, st: &axross_printer_core::PrinterStatus) -> Vec<String> {
    let mut f = Vec::new();
    if st.state != axross_printer_core::PrinterState::Unknown {
        f.push("status".to_string());
    }
    if !st.supplies.is_empty() {
        f.push("supplies".into());
    }
    if !caps.formats.is_empty() {
        f.push(format!("formats:{}", caps.formats.len()));
    }
    if caps.sides.iter().any(|s| s.starts_with("two-sided")) {
        f.push("duplex".into());
    }
    f
}

/// Ask one IPP/IPPS endpoint who it is (Get-Printer-Attributes: no document).
fn ask_ipp(ep: &mut Endpoint, ctx: &Ctx, opts: &UpgradeOpts) {
    let pspec = PrinterSpec {
        name: ep.uri.to_string(),
        uri: ep.uri.clone(),
        // (read-only questions only: no document ever goes over this client)
        saved: SavedPrinter {
            name: ep.uri.to_string(),
            uri: ep.uri.to_string(),
            allow_plain_ipp: true,
            ..Default::default()
        },
    };
    let pc = probe_ctx(ctx, opts, &ep.uri);
    let r = pspec.ipp_client(&pc).and_then(|(mut c, _)| {
        c.user = "anonymous".into();
        c.capabilities()
    });
    match r {
        Ok((caps, st)) => {
            ep.identity = ipp_identity(&caps);
            ep.features = features_of(&caps, &st);
        }
        Err(Error::Trust(axross_printer_core::error::TrustError::Unknown(c))) => {
            ep.needs_trust = true;
            ep.cert = c.sha256.clone();
            ep.note = "its certificate is not pinned yet".into();
        }
        Err(Error::Trust(axross_printer_core::error::TrustError::Changed { .. })) => {
            ep.note = "its certificate differs from the pinned one".into();
        }
        Err(Error::Cancelled) => {}
        Err(e) => ep.note = axross_printer_core::text::sanitize(&e.to_string(), 100),
    }
}

fn ask_endpoint(uri: PrinterUri, ctx: &Ctx, opts: &UpgradeOpts, pjl_ok: bool) -> Endpoint {
    let mut ep = Endpoint::closed(uri.clone());
    let per = Duration::from_secs(2);
    if axross_printer_core::net::connect(&uri.host, uri.port, Deadline::after(per), &ctx.cancel).is_err() {
        return ep;
    }
    ep.open = true;
    match uri.scheme {
        Scheme::Ipps | Scheme::Ipp => ask_ipp(&mut ep, ctx, opts),
        Scheme::Socket if pjl_ok => {
            // PJL only where the profile says the printer speaks it
            if let Ok(Some(r)) =
                axross_printer_raw::socket9100::pjl_query(&uri, Query::Id, Duration::from_millis(1500), &ctx.cancel)
            {
                ep.identity.serial = pjl_serial(&r.lines);
                ep.features.push("pjl".into());
            }
        }
        _ => {}
    }
    ep
}

/// The identity of the printer as it is reached now.
fn baseline(spec: &PrinterSpec, ctx: &Ctx, opts: &UpgradeOpts) -> Identity {
    let mut id = Identity::default();
    match spec.uri.scheme {
        Scheme::Ipp | Scheme::Ipps => {
            let mut pc = ctx.clone();
            pc.timeout = Duration::from_secs(3);
            pc.auth = None;
            pc.insecure_tls = false;
            if let Ok((mut c, _)) = spec.ipp_client(&pc) {
                c.user = "anonymous".into();
                if let Ok((caps, _)) = c.capabilities() {
                    id = ipp_identity(&caps);
                }
            }
        }
        Scheme::Socket | Scheme::Lpd => {
            if spec.saved.snmp
                && let Ok(s) = axross_printer_discover::snmp::identity(
                    &spec.uri.host,
                    opts.ports.snmp,
                    &ctx.snmp_community,
                    Duration::from_secs(3),
                    &ctx.cancel,
                )
            {
                id.serial = norm_serial(&s.serial);
                id.mac = norm_mac(&s.mac);
            }
            if spec.uri.scheme == Scheme::Socket
                && spec.saved.pjl
                && let Ok(Some(r)) = axross_printer_raw::socket9100::pjl_query(
                    &spec.uri,
                    Query::Id,
                    Duration::from_millis(1500),
                    &ctx.cancel,
                )
            {
                let s = pjl_serial(&r.lines);
                if id.serial.is_empty() {
                    id.serial = s;
                }
            }
        }
        Scheme::Usb => {
            if let Ok(p) = axross_printer_usb::find(&spec.uri) {
                let sn = if p.serial.is_empty() {
                    axross_printer_usb::DeviceId::parse(&p.device_id).sn
                } else {
                    p.serial.clone()
                };
                id.serial = norm_serial(&sn);
            } else if let Some(s) = &spec.uri.serial {
                id.serial = norm_serial(s);
            }
        }
    }
    if let Some(d) = hint_for(&opts.hints, &spec.uri) {
        id.fill_from(&Identity { uuid: norm_uuid(&d.uuid), ..Default::default() });
    }
    id
}

/// The endpoints to ask, for a printer reached at `spec.uri`.
fn candidates(spec: &PrinterSpec, ports: &ProbePorts) -> Vec<PrinterUri> {
    let host = &spec.uri.host;
    let own_path = (matches!(spec.uri.scheme, Scheme::Ipp | Scheme::Ipps) && spec.uri.path.starts_with('/'))
        .then(|| spec.uri.path.clone());
    let mut paths = vec!["/ipp/print".to_string()];
    if let Some(p) = own_path
        && !paths.contains(&p)
    {
        paths.insert(0, p);
    }
    let mut v: Vec<PrinterUri> = Vec::new();
    for port in &ports.ipps {
        for path in &paths {
            v.push(mk_uri(Scheme::Ipps, host, *port, path));
        }
    }
    for path in &paths {
        v.push(mk_uri(Scheme::Ipp, host, ports.ipp, path));
    }
    v.push(mk_uri(Scheme::Socket, host, ports.raw, ""));
    let queue =
        if spec.uri.scheme == Scheme::Lpd && !spec.uri.path.is_empty() { spec.uri.path.clone() } else { "lp".into() };
    v.push(mk_uri(Scheme::Lpd, host, ports.lpd, &queue));
    v.retain(|u| {
        !same_endpoint(u, &spec.uri) || (matches!(u.scheme, Scheme::Ipp | Scheme::Ipps) && u.path != spec.uri.path)
    });
    let mut seen: Vec<PrinterUri> = Vec::new();
    v.retain(|u| {
        let dup = seen.iter().any(|s| s == u);
        if !dup {
            seen.push(u.clone());
        }
        !dup
    });
    v.truncate(MAX_ENDPOINTS);
    v
}

/// Run `f` with a context whose cancel token also fires when the caller
/// cancels or the budget is used up (the workers' own time limits end them).
fn bounded<T>(ctx: &Ctx, budget: Duration, f: impl FnOnce(&Ctx) -> T) -> T {
    let own = CancelToken::new();
    let mut c = ctx.clone();
    c.cancel = own.clone();
    let caller = ctx.cancel.clone();
    let done = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|sc| {
        sc.spawn(|| {
            let end = Deadline::after(budget);
            while !done.load(std::sync::atomic::Ordering::SeqCst) {
                if end.expired() || caller.is_cancelled() {
                    own.cancel();
                    break;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        });
        let r = f(&c);
        done.store(true, std::sync::atomic::Ordering::SeqCst);
        r
    })
}

/// Probe the other protocols of the printer at `spec`, within the budget.
/// Nothing is stored here.
pub fn probe(spec: &PrinterSpec, ctx: &Ctx, opts: &UpgradeOpts) -> Result<AltEntry> {
    let r = bounded(ctx, opts.budget, |c| {
        if spec.uri.scheme == Scheme::Usb {
            return probe_usb(spec, c, opts);
        }
        let cands = candidates(spec, &opts.ports);
        let pjl_ok = spec.saved.pjl;
        let (base, mut eps) = std::thread::scope(|sc| {
            let b = sc.spawn(|| baseline(spec, c, opts));
            let hs: Vec<_> = cands.iter().map(|u| sc.spawn(|| ask_endpoint(u.clone(), c, opts, pjl_ok))).collect();
            let base = b.join().unwrap_or_default();
            let eps: Vec<Endpoint> = hs
                .into_iter()
                .zip(&cands)
                .map(|(h, u)| h.join().unwrap_or_else(|_| Endpoint::closed(u.clone())))
                .collect();
            (base, eps)
        });
        judge(&base, &mut eps, opts);
        entry_of(spec, &base, &eps)
    });
    if ctx.cancel.is_cancelled() {
        return Err(Error::Cancelled);
    }
    Ok(r)
}

/// Decide, per endpoint, whether it is the same device.
fn judge(base: &Identity, eps: &mut [Endpoint], opts: &UpgradeOpts) {
    // an IPPS endpoint whose certificate is not pinned shares its port with
    // plain IPP on many printers: the identity read there is the identity of
    // the same listener
    let plain: Vec<(u16, Identity)> = eps
        .iter()
        .filter(|e| e.uri.scheme == Scheme::Ipp && !e.identity.is_empty())
        .map(|e| (e.uri.port, e.identity.clone()))
        .collect();
    for e in eps.iter_mut() {
        if e.uri.scheme == Scheme::Ipps
            && e.needs_trust
            && e.identity.is_empty()
            && let Some((_, id)) = plain.iter().find(|(p, _)| *p == e.uri.port)
        {
            e.identity = id.clone();
        }
        if !e.open {
            continue;
        }
        let mut v = e.identity.compare(base);
        // discovery's TXT record: the same UUID advertised for this very endpoint
        if v == Verdict::Unknown
            && !base.uuid.is_empty()
            && let Some(d) = hint_for(&opts.hints, &e.uri)
        {
            let hu = norm_uuid(&d.uuid);
            if !hu.is_empty() {
                v = if hu == base.uuid { Verdict::Same("dns-sd uuid".into()) } else { Verdict::Different };
            }
        }
        e.verdict = v;
    }
}

fn entry_of(spec: &PrinterSpec, base: &Identity, eps: &[Endpoint]) -> AltEntry {
    AltEntry {
        name: spec.name.clone(),
        uri: spec.uri.to_string(),
        checked: now_secs(),
        failed: false,
        uuid: base.uuid.clone(),
        serial: base.serial.clone(),
        mac: base.mac.clone(),
        endpoints: eps
            .iter()
            .filter(|e| e.open)
            .map(|e| AltEndpoint {
                uri: e.uri.to_string(),
                verdict: match &e.verdict {
                    Verdict::Same(_) => "same",
                    Verdict::Different => "different",
                    Verdict::Unknown => "unproven",
                }
                .into(),
                proof: match &e.verdict {
                    Verdict::Same(p) => p.clone(),
                    _ => String::new(),
                },
                needs_trust: e.needs_trust,
                features: e.features.clone(),
                note: e.note.clone(),
            })
            .collect(),
        ..Default::default()
    }
}

/// A USB printer that is also on the network: the network printers we know
/// (saved ones, DNS-SD records) are asked who they are, and the one with the
/// same serial number is the same printer. Shown, never pushed.
fn probe_usb(spec: &PrinterSpec, ctx: &Ctx, opts: &UpgradeOpts) -> AltEntry {
    let base = baseline(spec, ctx, opts);
    let mut cand: Vec<PrinterUri> = Vec::new();
    // a printer marked "do not probe" or "never" gets no traffic from this either: not as a
    // saved printer, and not when discovery shows the same host
    let mut off_limits: Vec<String> = Vec::new();
    if let Ok(c) = ctx.store().load() {
        for p in &c.printers {
            if let Ok(u) = p.parsed_uri()
                && u.scheme != Scheme::Usb
            {
                if p.no_probe || p.upgrade_never {
                    off_limits.push(host_key(&u.host));
                }
            }
        }
        for p in c.printers {
            if let Ok(u) = p.parsed_uri()
                && u.scheme != Scheme::Usb
                && !(p.no_probe || p.upgrade_never)
            {
                cand.push(u);
            }
        }
    }
    for d in &opts.hints {
        if let Some(u) = d.uris.iter().find(|u| u.scheme == Scheme::Ipps).or_else(|| d.uris.first()) {
            cand.push(u.clone());
        }
    }
    cand.retain(|u| !off_limits.contains(&host_key(&u.host)));
    let mut hosts: Vec<String> = Vec::new();
    let mut ask: Vec<PrinterUri> = Vec::new();
    for u in cand {
        if !hosts.contains(&u.host) && hosts.len() < 6 {
            hosts.push(u.host.clone());
            let ps = ProbePorts { ..opts.ports.clone() };
            let fake = PrinterSpec { name: String::new(), uri: u.clone(), saved: SavedPrinter::default() };
            // the endpoint they are saved at, then the standard ones
            let mut list = vec![if matches!(u.scheme, Scheme::Ipp | Scheme::Ipps) {
                u.clone()
            } else {
                mk_uri(Scheme::Ipps, &u.host, ps.ipps[0], "/ipp/print")
            }];
            list.extend(candidates(&fake, &ps).into_iter().filter(|x| matches!(x.scheme, Scheme::Ipps | Scheme::Ipp)));
            for x in list {
                if !ask.contains(&x) && ask.len() < MAX_ENDPOINTS {
                    ask.push(x);
                }
            }
        }
    }
    let mut eps: Vec<Endpoint> = std::thread::scope(|sc| {
        let hs: Vec<_> = ask.iter().map(|u| sc.spawn(|| ask_endpoint(u.clone(), ctx, opts, false))).collect();
        hs.into_iter().zip(&ask).map(|(h, u)| h.join().unwrap_or_else(|_| Endpoint::closed(u.clone()))).collect()
    });
    judge(&base, &mut eps, opts);
    entry_of(spec, &base, &eps)
}

// ------------------------------------------------------------------ advice

/// A better protocol of the same printer, proven, offered to the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub target: String,
    pub scheme: Scheme,
    /// Why it is better, in short phrases (`encrypted`, `supply levels`, ...).
    pub reasons: Vec<String>,
    /// How it was shown to be the same printer.
    pub proof: String,
    /// IPPS: the certificate has to be confirmed first (the trust flow).
    pub needs_trust: bool,
}

impl Suggestion {
    pub fn protocol(&self) -> &'static str {
        match self.scheme {
            Scheme::Ipps => "IPPS",
            Scheme::Ipp => "IPP",
            Scheme::Socket => "raw 9100 with PJL",
            Scheme::Lpd => "LPD",
            Scheme::Usb => "USB",
        }
    }

    /// "This printer also speaks IPPS (encrypted, supply levels, duplex detection)"
    pub fn headline(&self) -> String {
        format!("This printer also speaks {} ({})", self.protocol(), self.reasons.join(", "))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Advice {
    /// The address the printer was reached at when this was found.
    pub uri: String,
    pub checked: u64,
    pub suggestion: Option<Suggestion>,
    /// What else answers (`ipp://... is available, unencrypted`), for the
    /// info line and the printer's page. Never a prompt.
    pub notes: Vec<String>,
}

fn scheme_of(u: &str) -> Option<Scheme> {
    PrinterUri::parse(u).ok().map(|u| u.scheme)
}

/// What the cached probe means for this printer's profile right now (the
/// opt-ins and the user's choices are read here, so a change applies at once).
pub fn advice(entry: &AltEntry, saved: &SavedPrinter, now: u64) -> Advice {
    let mut adv = Advice { uri: entry.uri.clone(), checked: entry.checked, ..Default::default() };
    let Some(cur) = scheme_of(&saved.uri) else { return adv };
    let usb = cur == Scheme::Usb;
    let mut best: Option<(&AltEndpoint, Scheme)> = None;
    for e in &entry.endpoints {
        let Some(s) = scheme_of(&e.uri) else { continue };
        match e.verdict.as_str() {
            "same" => {}
            "unproven" => {
                if !usb && rank(s) > rank(cur) {
                    adv.notes.push(format!("{} answers too, but could not be shown to be this printer", e.uri));
                }
                continue;
            }
            _ => continue,
        }
        if usb {
            adv.notes.push(format!("this USB printer is also on the network as {} (same {})", e.uri, e.proof));
            continue;
        }
        if rank(s) <= rank(cur) {
            continue;
        }
        let snoozed = entry.snooze_uri == e.uri && entry.snooze_until > now;
        // plain ipp:// only when the printer already uses something worse
        // and the user has allowed plain IPP for it; otherwise it is just mentioned
        let eligible = match s {
            Scheme::Ipps | Scheme::Socket => true,
            Scheme::Ipp => saved.allow_plain_ipp && matches!(cur, Scheme::Socket | Scheme::Lpd),
            _ => false,
        };
        if s == Scheme::Ipp && !eligible {
            adv.notes.push(format!("{} is available, unencrypted", e.uri));
            continue;
        }
        if !eligible || snoozed || saved.upgrade_never {
            continue;
        }
        if best.is_none_or(|(b, bs)| rank(s) > rank(bs) || (rank(s) == rank(bs) && port_of(&e.uri) < port_of(&b.uri))) {
            best = Some((e, s));
        }
    }
    if let Some((e, s)) = best {
        let mut reasons: Vec<String> = Vec::new();
        let has = |f: &str| e.features.iter().any(|x| x == f);
        match s {
            Scheme::Ipps => {
                reasons.push("encrypted".into());
                let cur_ipp = matches!(cur, Scheme::Ipp | Scheme::Ipps);
                if !cur_ipp {
                    if has("status") {
                        reasons.push("full status".into());
                    }
                    if has("supplies") {
                        reasons.push("supply levels".into());
                    }
                    if e.features.iter().any(|x| x.starts_with("formats:")) {
                        reasons.push("format negotiation".into());
                    }
                    if has("duplex") {
                        reasons.push("duplex detection".into());
                    }
                }
            }
            Scheme::Socket => {
                reasons.push("a direct data port instead of a spooler protocol".into());
                if has("pjl") {
                    reasons.push("PJL status".into());
                }
            }
            _ => {}
        }
        adv.suggestion = Some(Suggestion {
            target: e.uri.clone(),
            scheme: s,
            reasons,
            proof: e.proof.clone(),
            needs_trust: s == Scheme::Ipps && e.needs_trust,
        });
    }
    adv.notes.dedup();
    adv.notes.truncate(6);
    adv
}

fn port_of(u: &str) -> u16 {
    PrinterUri::parse(u).map(|u| u.port).unwrap_or(u16::MAX)
}

/// The cached answer is used unless the address changed, the last connection
/// failed, or it is a day old.
pub fn is_due(entry: Option<&AltEntry>, uri: &str, now: u64) -> bool {
    match entry {
        None => true,
        Some(e) => e.uri != uri || e.failed || now.saturating_sub(e.checked) >= RECHECK_SECS || e.checked > now + 3600,
    }
}

/// Look for a better protocol of a saved printer after a successful
/// connection: the cached answer when it is fresh, else a probe (which is
/// stored). A printer marked "do not probe" or "never" gets no traffic.
/// Never called before a print job; callers run it on a worker.
pub fn advise(spec: &PrinterSpec, ctx: &Ctx, opts: &UpgradeOpts) -> Result<Advice> {
    let store = ctx.store();
    let Some(saved) = store.find(&spec.name)? else { return Ok(Advice::default()) };
    if saved.no_probe || saved.upgrade_never {
        return Ok(Advice::default());
    }
    let mut saved = saved;
    // (what the caller overrides for this run counts, e.g. --allow-plain-ipp)
    saved.allow_plain_ipp |= spec.saved.allow_plain_ipp;
    let now = now_secs();
    let cached = store.load_alt(&spec.name);
    if !opts.force && !is_due(cached.as_ref(), &spec.uri.to_string(), now) {
        return Ok(advice(cached.as_ref().expect("not due means cached"), &saved, now));
    }
    let mut fresh = probe(spec, ctx, opts)?;
    // a "not now" survives a re-check
    if let Some(c) = &cached {
        fresh.snooze_uri = c.snooze_uri.clone();
        fresh.snooze_until = c.snooze_until;
    }
    let e2 = fresh.clone();
    if let Err(e) = store.update_alt(&spec.name, move |x| *x = e2) {
        log::warn!("the probe result could not be saved: {e}");
    }
    Ok(advice(&fresh, &saved, now))
}

/// A connection failed: look again at the next successful one.
pub fn note_failure(store: &Store, name: &str) {
    if store.load_alt(name).is_some() {
        let _ = store.update_alt(name, |e| e.failed = true);
    }
}

/// "Not now": hide this suggestion for a week.
pub fn snooze(store: &Store, name: &str, target: &str) -> Result<()> {
    let until = now_secs() + SNOOZE_SECS;
    store.update_alt(name, |e| {
        e.snooze_uri = target.to_string();
        e.snooze_until = until;
    })
}

/// "Never for this printer": no more suggestions and no more probing.
pub fn never(store: &Store, name: &str) -> Result<()> {
    set_flags(store, name, |p| p.upgrade_never = true)
}

fn set_flags(store: &Store, name: &str, f: impl FnOnce(&mut SavedPrinter)) -> Result<()> {
    let mut p = store.find(name)?.ok_or_else(|| Error::Usage(format!("no saved printer {name:?}")))?;
    f(&mut p);
    store.upsert(p)
}

/// "Do not probe" on or off.
pub fn set_no_probe(store: &Store, name: &str, on: bool) -> Result<()> {
    set_flags(store, name, |p| p.no_probe = on)
}

/// What the user has confirmed for one switch.
#[derive(Clone, Copy, Debug, Default)]
pub struct SwitchOpts {
    /// Move the printer to ANOTHER host (a USB printer found on the network): the user has
    /// seen who that is and accepts that the identity is only as strong as it says.
    pub confirm_other_host: bool,
}

/// How many kinds of identifier (UUID, serial number, MAC address) the two sides share
/// and that agree.
fn agreeing_kinds(a: &Identity, b: &Identity) -> usize {
    [(&a.uuid, &b.uuid), (&a.serial, &b.serial), (&a.mac, &b.mac)]
        .iter()
        .filter(|(x, y)| !x.is_empty() && x == y)
        .count()
}

/// Switch the printer to `target` (one of the endpoints of its last probe).
/// An IPPS target is asked again, with the certificate checked against the
/// pin (or the fingerprint in `ctx.trust_fingerprint`, which the user
/// confirmed), and must still be the same printer; only then is the
/// certificate pinned. The old profile stays as the fallback. A target on
/// another host than the profile's is refused (see [`switch_with`]).
pub fn switch(ctx: &Ctx, name: &str, target: &str) -> Result<SavedPrinter> {
    switch_with(ctx, name, target, SwitchOpts::default())
}

/// [`switch`], with what the user confirmed. A printer is never moved to
/// another HOST on the strength of a matching serial number alone: it is
/// printed on the label and handed out by the printer itself, so any host on
/// the network can repeat it. Only a USB printer may go to a network host, and
/// only when the user confirmed it (`confirm_other_host`) and the identity is
/// proven by at least two independent identifiers, or by a UUID over a TLS
/// certificate that was pinned before. Credentials are never sent to a
/// host the profile did not name.
pub fn switch_with(ctx: &Ctx, name: &str, target: &str, so: SwitchOpts) -> Result<SavedPrinter> {
    let store = ctx.store();
    let old = store.find(name)?.ok_or_else(|| Error::Usage(format!("no saved printer {name:?}")))?;
    let entry = store.load_alt(name).ok_or_else(|| {
        Error::Usage(
            "nothing is known about other protocols of this printer yet: run `axross-printer upgrade -P NAME --check`"
                .into(),
        )
    })?;
    let ep = entry
        .endpoints
        .iter()
        .find(|e| e.uri == target)
        .ok_or_else(|| Error::Usage(format!("{target} is not among the endpoints found for {name:?}")))?;
    if ep.verdict == "different" {
        return Err(not_same());
    }
    let turi = PrinterUri::parse(target)?;
    let cur = old.parsed_uri()?;
    let other_host = cur.scheme == Scheme::Usb || host_key(&cur.host) != host_key(&turi.host);
    if other_host {
        if cur.scheme != Scheme::Usb {
            return Err(Error::Local(format!(
                "{target} is on another host than {name:?} ({}): a printer is not moved to another host. Save it again with `axross-printer add` if it really moved",
                cur.host
            )));
        }
        if !so.confirm_other_host {
            return Err(Error::Local(format!(
                "warning: {target} is another host than this USB printer. The identity is weakly proven (serial number {}, which is printed on the label and public); the printer is not switched. Check that {} is your printer, then repeat with --confirm-other-host",
                if entry.serial.is_empty() { "unknown" } else { entry.serial.as_str() },
                turi.host
            )));
        }
    }
    let base = Identity { uuid: entry.uuid.clone(), serial: entry.serial.clone(), mac: entry.mac.clone() };
    // credentials go to the host the profile named, nowhere else
    let mut ctx_owned;
    let ctx = if other_host {
        ctx_owned = ctx.clone();
        ctx_owned.auth = None;
        &ctx_owned
    } else {
        ctx
    };
    let mut to_pin = None;
    if matches!(turi.scheme, Scheme::Ipps | Scheme::Ipp) {
        let pspec = PrinterSpec {
            name: name.to_string(),
            uri: turi.clone(),
            saved: SavedPrinter { allow_plain_ipp: old.allow_plain_ipp, ..old.clone() },
        };
        let (client, pin) = pspec.ipp_client(ctx)?;
        let (caps, _) = client.capabilities()?;
        let seen = ipp_identity(&caps);
        match seen.compare(&base) {
            Verdict::Different => return Err(not_same()),
            Verdict::Same(_) => {}
            // The cached "same" of an IPPS endpoint whose certificate was not pinned at probe time
            // (`needs_trust`) is the identity of the plain IPP listener on the same port number,
            // not of the TLS endpoint: it stands in for nothing. The identity is read over TLS
            // here (the certificate checked against the pin), and has to agree by itself.
            Verdict::Unknown
                if ep.verdict == "same" && !other_host && !(turi.scheme == Scheme::Ipps && ep.needs_trust) => {}
            Verdict::Unknown => {
                return Err(Error::Local(
                    "this endpoint could not be shown to be the same printer: nothing was changed".into(),
                ));
            }
        }
        if other_host {
            // two independent proofs, or the UUID over a certificate that was pinned before
            let pinned_uuid =
                turi.scheme == Scheme::Ipps && pin.is_none() && !base.uuid.is_empty() && base.uuid == seen.uuid;
            if agreeing_kinds(&base, &seen) < 2 && !pinned_uuid {
                return Err(Error::Local(format!(
                    "the identity of {} is only weakly proven (one identifier, a serial number, is not enough to move a printer to another host): nothing was changed",
                    turi.host
                )));
            }
        }
        to_pin = pin;
    } else if ep.verdict != "same" || other_host {
        // (raw 9100 and LPD say nothing that could prove a host; only the same host is accepted)
        return Err(Error::Local(
            "this endpoint could not be shown to be the same printer: nothing was changed".into(),
        ));
    }
    if let Some(fp) = to_pin {
        store.set_pin(&turi.authority(), &fp)?;
    }
    let mut new = old.clone();
    new.fallback = None;
    new.uri = turi.to_string();
    match turi.scheme {
        Scheme::Ipps => {
            new.language = None;
            new.pjl = false;
            new.allow_plain_ipp = false;
        }
        Scheme::Ipp => {}
        _ => {}
    }
    let mut kept = old;
    kept.fallback = None;
    new.fallback = Some(Box::new(kept));
    store.upsert(new.clone())?;
    // the address changed: the next successful connection looks again
    let _ = store.update_alt(name, |e| e.checked = 0);
    Ok(new)
}

fn not_same() -> Error {
    Error::Local(
        "that endpoint answers with another printer's identity (a different UUID or serial number): nothing was changed"
            .into(),
    )
}

/// Back to the profile the printer had before the last switch (the two swap,
/// so it can be switched forward again). The switch is not suggested again
/// for a week.
pub fn revert(store: &Store, name: &str) -> Result<SavedPrinter> {
    let cur = store.find(name)?.ok_or_else(|| Error::Usage(format!("no saved printer {name:?}")))?;
    let Some(fb) = cur.fallback.clone() else {
        return Err(Error::Usage("this printer has no earlier address to go back to".into()));
    };
    let mut back = *fb;
    let mut forward = cur.clone();
    forward.fallback = None;
    back.fallback = Some(Box::new(forward));
    store.upsert(back.clone())?;
    let _ = snooze(store, name, &cur.uri);
    let _ = store.update_alt(name, |e| e.checked = 0);
    Ok(back)
}

/// With the setting on, an IPPS suggestion whose certificate is pinned already
/// is taken at once; one that needs a first-use pin is returned for the
/// user's confirmation (the trust flow). `Ok(None)`: nothing was switched.
pub fn auto_switch(ctx: &Ctx, name: &str, adv: &Advice, settings: &Settings) -> Result<Option<SavedPrinter>> {
    let Some(s) = &adv.suggestion else { return Ok(None) };
    if !settings.auto_upgrade_ipps || s.scheme != Scheme::Ipps || s.needs_trust {
        return Ok(None);
    }
    switch(ctx, name, &s.target).map(Some)
}

/// The words of the CLI's `info:` lines for this advice.
pub fn info_lines(name: &str, adv: &Advice) -> Vec<String> {
    let mut v = Vec::new();
    if let Some(s) = &adv.suggestion {
        let to = match s.scheme {
            Scheme::Ipps => "ipps",
            Scheme::Ipp => "ipp",
            Scheme::Socket => "raw",
            _ => "",
        };
        v.push(format!(
            "info: {} at {} (same printer, shown by {}). Switch with: axross-printer upgrade -P {} --to {}{}",
            s.headline(),
            s.target,
            if s.proof.is_empty() { "its answers" } else { &s.proof },
            shell_word(name),
            to,
            if s.needs_trust { " (its certificate has to be confirmed first)" } else { "" }
        ));
    }
    for n in &adv.notes {
        v.push(format!("info: {n}"));
    }
    v
}

fn shell_word(s: &str) -> String {
    if s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) {
        s.to_string()
    } else {
        format!("'{s}'")
    }
}
