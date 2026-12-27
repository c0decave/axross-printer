//! IPP operations over HTTP(S): Get-Printer-Attributes, Print-Job,
//! Validate-Job, Get-Jobs, Get-Job-Attributes, Cancel-Job, Identify-Printer.

use crate::codec::{self, Attribute, Group, Message, Value, tag};
use crate::http::{self, Body, Request};
use crate::net::{self, TimedStream};
use crate::tls::{self, Conn, TrustMode};
use axross_printer_core::caps::{Capabilities, JobInfo, JobState, PrinterState, PrinterStatus, Supply};
use axross_printer_core::job::{Color, Duplex, MediaSize, Orientation, Quality, Scaling};
use axross_printer_core::{CancelToken, Deadline, Error, JobOptions, PrinterUri, Result, Scheme};
use std::io::{Cursor, Read};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

pub mod op {
    pub const PRINT_JOB: u16 = 0x0002;
    pub const VALIDATE_JOB: u16 = 0x0004;
    pub const CANCEL_JOB: u16 = 0x0008;
    pub const GET_JOB_ATTRIBUTES: u16 = 0x0009;
    pub const GET_JOBS: u16 = 0x000a;
    pub const GET_PRINTER_ATTRIBUTES: u16 = 0x000b;
    pub const IDENTIFY_PRINTER: u16 = 0x003c;
}

/// The attributes the tool uses (docs/DESIGN.md 2.1).
pub const WANTED: &[&str] = &[
    "printer-name",
    "printer-info",
    "printer-location",
    "printer-make-and-model",
    "printer-device-id",
    "printer-uuid",
    "document-format-supported",
    "document-format-default",
    "document-format-preferred",
    "ipp-features-supported",
    "ipp-versions-supported",
    "operations-supported",
    "pwg-raster-document-resolution-supported",
    "pwg-raster-document-type-supported",
    "pwg-raster-document-sheet-back",
    "urf-supported",
    "pclm-source-resolution-supported",
    "pclm-strip-height-preferred",
    "pclm-compression-method-preferred",
    "print-color-mode-supported",
    "sides-supported",
    "media-supported",
    "media-ready",
    "media-default",
    "printer-resolution-supported",
    "print-quality-supported",
    "copies-supported",
    "page-ranges-supported",
    "printer-state",
    "printer-state-reasons",
    "printer-state-message",
    "printer-is-accepting-jobs",
    "marker-names",
    "marker-levels",
    "marker-colors",
    "marker-types",
    "marker-low-levels",
    "uri-authentication-supported",
    "uri-security-supported",
    "printer-impressions-completed",
];

/// Where a document comes from: a function that makes a fresh reader of the
/// whole document each time it is called (a retry sends it again).
pub type DocSource<'a> = &'a (dyn Fn() -> Box<dyn Read + Send> + Send + Sync);

/// The `Host` header: the host (IPv6 literals in brackets) with the port
/// unless it is the default one.
pub fn host_header(uri: &PrinterUri) -> String {
    // an IPv6 zone id (`fe80::1%eth0`) is written `%25eth0` in a URI host (RFC 6874)
    let host = match uri.host.split_once('%') {
        Some((addr, zone)) if addr.contains(':') && !zone.starts_with("25") => format!("[{addr}%25{zone}]"),
        _ if uri.host.contains(':') => format!("[{}]", uri.host),
        _ => uri.host.clone(),
    };
    if uri.port == uri.scheme.default_port() || uri.port == 80 { host } else { format!("{host}:{}", uri.port) }
}

pub struct IppClient {
    pub uri: PrinterUri,
    pub trust: TrustMode,
    pub user: String,
    pub auth: Option<(String, String)>,
    pub cancel: CancelToken,
    /// Time budget of one request (connect, send, answer).
    pub timeout: Duration,
    /// Plain `ipp://` is used only when the printer's opt-in says so.
    allow_plain: bool,
    request_id: AtomicU32,
    version: std::sync::Mutex<(u8, u8)>,
    /// What the printer said it did not take as asked (status 0x0001 and
    /// 0x0002: ignored or substituted attributes), until [`IppClient::take_notes`].
    notes: std::sync::Mutex<Vec<String>>,
}

pub const MAX_RESPONSE: usize = 1 << 20;

/// Documents of at least this size are announced with `Expect: 100-continue`.
const EXPECT_FROM: u64 = 1 << 20;

/// The `unsupported-attributes` group of an answer as `name=value` strings.
fn describe_unsupported(ans: &Message) -> Vec<String> {
    let mut out = Vec::new();
    for g in ans.groups_of(tag::UNSUPPORTED) {
        for a in g.attrs.iter().take(20) {
            let v = a.values.first().map(|v| match v {
                Value::OutOfBand(_) => String::new(),
                v => v
                    .as_str()
                    .map(str::to_string)
                    .or_else(|| v.as_int().map(|i| i.to_string()))
                    .unwrap_or_default(),
            });
            let name = axross_printer_core::text::sanitize(&a.name, 64);
            out.push(match v.filter(|v| !v.is_empty()) {
                Some(v) => format!("{name}={}", axross_printer_core::text::sanitize(&v, 64)),
                None => name,
            });
        }
    }
    out
}

impl IppClient {
    pub fn new(uri: PrinterUri, trust: TrustMode, allow_plain: bool) -> Result<IppClient> {
        match uri.scheme {
            Scheme::Ipps => {}
            Scheme::Ipp if allow_plain => {}
            Scheme::Ipp => {
                return Err(Error::Usage(
                    "plain ipp:// is not encrypted: it is used only for printers saved with the plain-ipp opt-in (add --allow-plain-ipp)".into(),
                ));
            }
            _ => return Err(Error::Usage(format!("{} is not an IPP address", uri))),
        }
        let user = std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_else(|_| "anonymous".into());
        Ok(IppClient {
            uri,
            trust,
            user: axross_printer_core::text::sanitize(&user, 64),
            auth: None,
            cancel: CancelToken::new(),
            timeout: Duration::from_secs(15),
            allow_plain,
            request_id: AtomicU32::new(1),
            notes: Default::default(),
            version: std::sync::Mutex::new((2, 0)),
        })
    }

    pub fn printer_uri_attr(&self) -> String {
        self.uri.to_string()
    }

    fn open(&self, uri: &PrinterUri, deadline: Deadline) -> Result<Conn> {
        let sock = net::connect(&uri.host, uri.port, deadline, &self.cancel)?;
        let ts = TimedStream::new(sock, deadline, self.cancel.clone());
        if uri.scheme == Scheme::Ipps {
            let s = tls::connect(ts, &uri.host, &uri.authority(), self.trust.clone())?;
            Ok(Conn::Tls(Box::new(s)))
        } else {
            Ok(Conn::Plain(ts))
        }
    }

    fn base_request(&self, code: u16, uri: &PrinterUri) -> Message {
        let mut g = Group::new(tag::OPERATION);
        g.attrs.push(Attribute::new("attributes-charset", Value::Charset("utf-8".into())));
        g.attrs.push(Attribute::new("attributes-natural-language", Value::NaturalLanguage("en".into())));
        g.attrs.push(Attribute::new("printer-uri", Value::Uri(uri.to_string())));
        g.attrs.push(Attribute::new(
            "requesting-user-name",
            Value::Name(axross_printer_core::text::sanitize_bytes(&self.user, 255)),
        ));
        Message {
            version: *self.version.lock().unwrap_or_else(|e| e.into_inner()),
            code,
            request_id: self.request_id.fetch_add(1, Ordering::SeqCst),
            groups: vec![g],
            data: Vec::new(),
        }
    }

    /// Send one request (with an optional document), return the decoded answer.
    /// IPP errors are returned as `Error::Rejected`.
    pub fn send(&self, mut msg: Message, doc: Option<(DocSource<'_>, Option<u64>)>) -> Result<Message> {
        let deadline = Deadline::after(self.timeout);
        self.send_until(&mut msg, doc, deadline)
    }

    pub fn send_until(
        &self,
        msg: &mut Message,
        doc: Option<(DocSource<'_>, Option<u64>)>,
        deadline: Deadline,
    ) -> Result<Message> {
        // a retry (IPP 1.1 after "version not supported") sends the document
        // again: every attempt asks the source for a fresh reader
        let uri = self.uri.clone();
        let mut retried_version = false;
        let mut no_expect = false;
        loop {
            let head = codec::encode(msg)?;
            let mut headers = vec![
                ("Content-Type".to_string(), "application/ipp".to_string()),
                ("Accept".to_string(), "application/ipp".to_string()),
            ];
            if let Some((u, p)) = &self.auth {
                if uri.scheme != Scheme::Ipps {
                    return Err(Error::Usage("a password is never sent over plain ipp://".into()));
                }
                if self.trust == TrustMode::Insecure {
                    return Err(Error::Usage(
                        "a password is never sent over a connection whose certificate is not checked (--insecure-tls): pin the printer's certificate first".into(),
                    ));
                }
                headers.push(("Authorization".into(), format!("Basic {}", base64(format!("{u}:{p}").as_bytes()))));
            }
            // a big document: ask first (`Expect: 100-continue`), so that a 401,
            // 413 or 426 arrives before the upload and not after it
            let expect_continue = !no_expect && doc.as_ref().is_some_and(|(_, l)| l.is_some_and(|n| n >= EXPECT_FROM));
            let body = match &doc {
                None => Body::Bytes(head),
                Some((source, len)) => {
                    let total = len.map(|l| l + head.len() as u64);
                    Body::Stream(Box::new(Cursor::new(head).chain(source())), total)
                }
            };
            let mut conn = self.open(&uri, deadline)?;
            conn.set_idle(Some(Duration::from_secs(60)));
            let host = host_header(&uri);
            let resp =
                http::exchange(&mut conn, Request { path: uri.path.clone(), host, headers, body, expect_continue }, MAX_RESPONSE)?;
            match resp.head.status {
                200 => {}
                // A redirect of a POST with a streamed document cannot be replayed
                // safely, and following one would hand the document (and any
                // password) to whatever the printer names: never followed. The
                // location is shown so that the printer can be saved with it
                // (docs/DESIGN.md 5.1).
                301 | 302 | 307 | 308 => {
                    let loc = axross_printer_core::text::sanitize(resp.head.header("location").unwrap_or(""), 200);
                    return Err(Error::Unsupported(format!(
                        "the printer redirects to {loc} (HTTP {}): not followed. Save the printer with that address if it is the right one",
                        resp.head.status
                    )));
                }
                401 | 403 => {
                    return Err(Error::Rejected {
                        status: format!("http-{}", resp.head.status),
                        message: "authentication required (--user, --password-file)".into(),
                    });
                }
                // a firmware that does not know `Expect`: once more without it
                417 if expect_continue => {
                    no_expect = true;
                    continue;
                }
                426 => {
                    return Err(Error::Unsupported("the printer requires an encrypted connection: use ipps://".into()));
                }
                s => {
                    return Err(Error::Rejected { status: format!("http-{s}"), message: resp.head.reason });
                }
            }
            let ans = codec::decode(&resp.body)?;
            // the answer must belong to THIS request (RFC 8011 4.1.1)
            if ans.request_id != msg.request_id {
                return Err(Error::Protocol(format!(
                    "the answer is for request {} but request {} was sent",
                    ans.request_id, msg.request_id
                )));
            }
            if ans.code == 0x0503 && !retried_version && msg.version != (1, 1) {
                // server-error-version-not-supported: speak 1.1
                retried_version = true;
                msg.version = (1, 1);
                *self.version.lock().unwrap_or_else(|e| e.into_inner()) = (1, 1);
                continue;
            }
            if ans.code >= 0x0100 {
                let message = ans
                    .group(tag::OPERATION)
                    .and_then(|g| g.str("status-message"))
                    .map(|m| axross_printer_core::text::sanitize(m, 200))
                    .unwrap_or_default();
                return Err(Error::Rejected { status: codec::status_name(ans.code).to_string(), message });
            }
            // successful-ok-ignored-or-substituted-attributes (0x0001) and
            // ...-conflicting-attributes (0x0002): the job runs, but not as asked
            if matches!(ans.code, 0x0001 | 0x0002) {
                let notes = describe_unsupported(&ans);
                self.notes.lock().unwrap_or_else(|e| e.into_inner()).extend(notes);
            }
            return Ok(ans);
        }
    }

    /// The attributes the printer ignored or changed in the answers since the
    /// last call (e.g. `copies=3`, `sides=two-sided-long-edge`).
    pub fn take_notes(&self) -> Vec<String> {
        std::mem::take(&mut *self.notes.lock().unwrap_or_else(|e| e.into_inner()))
    }

    pub fn get_printer_attributes(&self, wanted: &[&str]) -> Result<Group> {
        let mut m = self.base_request(op::GET_PRINTER_ATTRIBUTES, &self.uri);
        if !wanted.is_empty() {
            m.groups[0].attrs.push(Attribute::set(
                "requested-attributes",
                wanted.iter().map(|w| Value::Keyword(w.to_string())).collect(),
            ));
        }
        let a = self.send(m, None)?;
        a.groups
            .into_iter()
            .find(|g| g.tag == tag::PRINTER)
            .ok_or_else(|| Error::Protocol("no printer attributes in the answer".into()))
    }

    pub fn capabilities(&self) -> Result<(Capabilities, PrinterStatus)> {
        let g = self.get_printer_attributes(WANTED)?;
        Ok((parse_caps(&g), parse_status(&g)))
    }

    pub fn status(&self) -> Result<PrinterStatus> {
        let g = self.get_printer_attributes(&[
            "printer-state",
            "printer-state-reasons",
            "printer-state-message",
            "printer-is-accepting-jobs",
            "marker-names",
            "marker-levels",
            "marker-colors",
            "marker-types",
            "marker-low-levels",
            "printer-impressions-completed",
        ])?;
        Ok(parse_status(&g))
    }

    fn job_op(&self, code: u16, job_attrs: Vec<Attribute>, format: Option<&str>, name: &str) -> Message {
        let mut m = self.base_request(code, &self.uri);
        let g = &mut m.groups[0];
        g.attrs.push(Attribute::new("job-name", Value::Name(axross_printer_core::text::sanitize_bytes(name, 255))));
        if let Some(f) = format {
            g.attrs.push(Attribute::new("document-format", Value::MimeType(f.to_string())));
        }
        if !job_attrs.is_empty() {
            m.groups.push(Group { tag: tag::JOB, attrs: job_attrs });
        }
        m
    }

    /// Validate-Job: an unsupported option fails before any data is sent.
    pub fn validate_job(&self, job_attrs: Vec<Attribute>, format: &str, name: &str) -> Result<()> {
        let m = self.job_op(op::VALIDATE_JOB, job_attrs, Some(format), name);
        self.send(m, None).map(|_| ())
    }

    /// Print-Job with the document streamed from a reader made by `doc` (called
    /// again for a retry). Returns the job id.
    pub fn print_job(
        &self,
        job_attrs: Vec<Attribute>,
        format: &str,
        name: &str,
        doc: DocSource<'_>,
        len: Option<u64>,
        deadline: Deadline,
    ) -> Result<u32> {
        let mut m = self.job_op(op::PRINT_JOB, job_attrs, Some(format), name);
        let a = self.send_until(&mut m, Some((doc, len)), deadline)?;
        Ok(a.group(tag::JOB).and_then(|g| g.int("job-id")).unwrap_or(0).max(0) as u32)
    }

    pub fn get_jobs(&self, completed: bool, mine: bool) -> Result<Vec<JobInfo>> {
        let mut m = self.base_request(op::GET_JOBS, &self.uri);
        let g = &mut m.groups[0];
        g.attrs.push(Attribute::new(
            "which-jobs",
            Value::Keyword(if completed { "completed" } else { "not-completed" }.into()),
        ));
        g.attrs.push(Attribute::new("limit", Value::Integer(100)));
        if mine {
            g.attrs.push(Attribute::new("my-jobs", Value::Boolean(true)));
        }
        g.attrs.push(Attribute::set(
            "requested-attributes",
            [
                "job-id",
                "job-name",
                "job-state",
                "job-state-reasons",
                "job-originating-user-name",
                "job-k-octets",
                "job-impressions-completed",
            ]
            .iter()
            .map(|s| Value::Keyword(s.to_string()))
            .collect(),
        ));
        let a = self.send(m, None)?;
        Ok(a.groups_of(tag::JOB).take(100).map(parse_job).collect())
    }

    pub fn get_job(&self, id: u32) -> Result<JobInfo> {
        let mut m = self.base_request(op::GET_JOB_ATTRIBUTES, &self.uri);
        m.groups[0].attrs.push(Attribute::new("job-id", Value::Integer(id as i32)));
        let a = self.send(m, None)?;
        a.group(tag::JOB).map(parse_job).ok_or_else(|| Error::Protocol("no job attributes in the answer".into()))
    }

    pub fn cancel_job(&self, id: u32) -> Result<()> {
        let mut m = self.base_request(op::CANCEL_JOB, &self.uri);
        m.groups[0].attrs.push(Attribute::new("job-id", Value::Integer(id as i32)));
        self.send(m, None).map(|_| ())
    }

    pub fn identify(&self) -> Result<()> {
        let mut m = self.base_request(op::IDENTIFY_PRINTER, &self.uri);
        m.groups[0].attrs.push(Attribute::set(
            "identify-actions",
            vec![Value::Keyword("sound".into()), Value::Keyword("flash".into())],
        ));
        self.send(m, None).map(|_| ())
    }
}

// ---------------------------------------------------------------- parsing

fn resolutions(g: &Group, name: &str) -> Vec<(u32, u32)> {
    g.values(name)
        .iter()
        .filter_map(|v| match v {
            Value::Resolution(x, y, u) if *x > 0 && *y > 0 => {
                let k = if *u == 4 { 2.54 } else { 1.0 };
                Some(((*x as f64 * k).round() as u32, (*y as f64 * k).round() as u32))
            }
            _ => None,
        })
        .collect()
}

fn clean(s: &str, n: usize) -> String {
    axross_printer_core::text::sanitize(s, n)
}

pub fn parse_caps(g: &Group) -> Capabilities {
    let mut c = Capabilities {
        make_model: clean(g.str("printer-make-and-model").unwrap_or(""), 120),
        info: clean(g.str("printer-info").unwrap_or(""), 120),
        location: clean(g.str("printer-location").unwrap_or(""), 120),
        uuid: clean(g.str("printer-uuid").unwrap_or(""), 80),
        device_id: clean(g.str("printer-device-id").unwrap_or(""), 400),
        ipp_versions: g.strings("ipp-versions-supported"),
        ipp_features: g.strings("ipp-features-supported"),
        formats: g.strings("document-format-supported").into_iter().take(64).collect(),
        format_default: g.str("document-format-default").unwrap_or("").to_string(),
        format_preferred: g.str("document-format-preferred").unwrap_or("").to_string(),
        operations: g.ints("operations-supported").into_iter().filter_map(|o| u16::try_from(o).ok()).collect(),
        pwg_resolutions: resolutions(g, "pwg-raster-document-resolution-supported"),
        pwg_color_types: g.strings("pwg-raster-document-type-supported"),
        pwg_sheet_back: g.str("pwg-raster-document-sheet-back").unwrap_or("").to_string(),
        urf: g.strings("urf-supported"),
        pclm_resolutions: resolutions(g, "pclm-source-resolution-supported"),
        pclm_strip_height: g.int("pclm-strip-height-preferred").and_then(|v| u32::try_from(v).ok()),
        pclm_compression: g.strings("pclm-compression-method-preferred"),
        color_modes: g.strings("print-color-mode-supported"),
        sides: g.strings("sides-supported"),
        media: g.strings("media-supported").into_iter().take(200).collect(),
        media_ready: g.strings("media-ready"),
        media_default: g.str("media-default").unwrap_or("").to_string(),
        resolutions: resolutions(g, "printer-resolution-supported"),
        qualities: g.ints("print-quality-supported").into_iter().filter_map(|q| u32::try_from(q).ok()).collect(),
        copies_max: g.values("copies-supported").iter().find_map(|v| match v {
            Value::Range(_, hi) => u32::try_from(*hi).ok(),
            Value::Integer(i) => u32::try_from(*i).ok(),
            _ => None,
        }),
        page_ranges: g.bool("page-ranges-supported").unwrap_or(false),
        auth: g.strings("uri-authentication-supported"),
        security: g.strings("uri-security-supported"),
    };
    // the one-element "pdf only" printers that advertise `application/octet-stream` etc. stay as they are
    c.ipp_versions.truncate(8);
    c
}

pub fn parse_status(g: &Group) -> PrinterStatus {
    let state = match g.int("printer-state") {
        Some(3) => PrinterState::Idle,
        Some(4) => PrinterState::Processing,
        Some(5) => PrinterState::Stopped,
        _ => PrinterState::Unknown,
    };
    let names = g.strings("marker-names");
    let levels = g.ints("marker-levels");
    let colors = g.strings("marker-colors");
    let types = g.strings("marker-types");
    let low: Vec<i32> = g.ints("marker-low-levels");
    let mut supplies = Vec::new();
    for (i, n) in names.iter().enumerate().take(32) {
        let level = levels.get(i).copied().filter(|l| (0..=100).contains(l)).map(|l| l as u8);
        let color = colors
            .get(i)
            .filter(|c| c.len() == 7 && c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit()))
            .cloned();
        let low_flag = match (level, low.get(i)) {
            (Some(l), Some(t)) => (l as i32) <= *t && *t > 0,
            _ => false,
        };
        supplies.push(Supply {
            name: clean(n, 60),
            kind: clean(types.get(i).map(String::as_str).unwrap_or(""), 30),
            level,
            color,
            low: low_flag,
        });
    }
    PrinterStatus {
        state,
        reasons: g.strings("printer-state-reasons").iter().map(|r| clean(r, 80)).take(32).collect(),
        message: clean(g.str("printer-state-message").unwrap_or(""), 200),
        accepting_jobs: g.bool("printer-is-accepting-jobs"),
        supplies,
        page_count: g.int("printer-impressions-completed").and_then(|v| u64::try_from(v).ok()),
        sources: vec!["ipp".into()],
    }
}

pub fn parse_job(g: &Group) -> JobInfo {
    JobInfo {
        id: g.int("job-id").and_then(|v| u32::try_from(v).ok()).unwrap_or(0),
        name: clean(g.str("job-name").unwrap_or(""), 120),
        user: clean(g.str("job-originating-user-name").unwrap_or(""), 64),
        state: g.int("job-state").map(JobState::from_ipp).unwrap_or(JobState::Unknown),
        reasons: g.strings("job-state-reasons").iter().map(|r| clean(r, 80)).take(16).collect(),
        size_kib: g.int("job-k-octets").and_then(|v| u32::try_from(v).ok()),
        impressions_completed: g.int("job-impressions-completed").and_then(|v| u32::try_from(v).ok()),
    }
}

/// The printer's name for the media of `size`, when it lists one of the same
/// dimensions (within 1 mm) - printers name `letter` in different ways.
pub fn match_media(caps: &Capabilities, want: &MediaSize) -> Option<String> {
    if caps.media.contains(&want.name) {
        return Some(want.name.clone());
    }
    caps.media.iter().find_map(|m| {
        let s = MediaSize::from_pwg(m)?;
        (s.w.abs_diff(want.w) <= 100 && s.h.abs_diff(want.h) <= 100).then(|| m.clone())
    })
}

/// Job template attributes for the options. `ranges`: also send
/// `page-ranges` (the printer applies them: PDF passthrough).
pub fn job_attributes(opts: &JobOptions, caps: Option<&Capabilities>, ranges: bool) -> Vec<Attribute> {
    let mut v = Vec::new();
    let lists = |f: fn(&Capabilities) -> &Vec<String>, key: &str| {
        caps.is_none_or(|c| f(c).is_empty() || f(c).iter().any(|k| k == key))
    };
    if opts.copies > 1 {
        v.push(Attribute::new("copies", Value::Integer(opts.copies as i32)));
    }
    let sides = opts.duplex.ipp();
    if (opts.duplex != Duplex::Off || caps.is_some_and(|c| c.sides.iter().any(|s| s == sides)))
        && lists(|c| &c.sides, sides)
    {
        v.push(Attribute::new("sides", Value::Keyword(sides.into())));
    }
    if let Some(m) = &opts.media
        && let Ok(size) = MediaSize::resolve(m)
    {
        let name = caps.and_then(|c| match_media(c, &size)).unwrap_or(size.name);
        v.push(Attribute::new("media", Value::Keyword(name)));
    }
    if let Some(mode) = opts.color.ipp()
        && lists(|c| &c.color_modes, mode)
    {
        v.push(Attribute::new("print-color-mode", Value::Keyword(mode.into())));
    }
    if opts.quality != Quality::Normal {
        v.push(Attribute::new("print-quality", Value::Enum(opts.quality.ipp())));
    }
    match opts.orientation {
        Orientation::Auto => {}
        Orientation::Portrait => v.push(Attribute::new("orientation-requested", Value::Enum(3))),
        Orientation::Landscape => v.push(Attribute::new("orientation-requested", Value::Enum(4))),
    }
    if opts.scaling != Scaling::Fit {
        v.push(Attribute::new("print-scaling", Value::Keyword(opts.scaling.ipp().into())));
    }
    if ranges && !opts.ranges.is_all() {
        let vals = opts
            .ranges
            .0
            .iter()
            .map(|&(a, b)| Value::Range(a as i32, if b == u32::MAX { i32::MAX } else { b as i32 }))
            .collect();
        v.push(Attribute::set("page-ranges", vals));
    }
    let _ = Color::Auto;
    v
}

fn base64(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_works() {
        assert_eq!(base64(b"user:pass"), "dXNlcjpwYXNz");
        assert_eq!(base64(b"a"), "YQ==");
        assert_eq!(base64(b"ab"), "YWI=");
    }

    #[test]
    fn job_attrs_follow_the_options() {
        let o = JobOptions {
            copies: 3,
            duplex: Duplex::Long,
            media: Some("a4".into()),
            color: Color::Gray,
            quality: Quality::High,
            ranges: axross_printer_core::PageRanges::parse("2-3").unwrap(),
            ..Default::default()
        };
        let a = job_attributes(&o, None, true);
        let names: Vec<&str> = a.iter().map(|x| x.name.as_str()).collect();
        assert_eq!(names, ["copies", "sides", "media", "print-color-mode", "print-quality", "page-ranges"]);
        assert_eq!(a[1].values[0], Value::Keyword("two-sided-long-edge".into()));
        assert_eq!(a[2].values[0], Value::Keyword("iso_a4_210x297mm".into()));
        let b = job_attributes(&o, None, false);
        assert!(!b.iter().any(|x| x.name == "page-ranges"));
    }

    #[test]
    fn options_the_printer_does_not_list_are_left_out() {
        let caps = Capabilities {
            color_modes: vec!["monochrome".into()],
            sides: vec!["one-sided".into()],
            ..Default::default()
        };
        let o = JobOptions { color: Color::Color, duplex: Duplex::Long, ..Default::default() };
        assert!(job_attributes(&o, Some(&caps), false).is_empty());
    }

    #[test]
    fn media_name_matching() {
        let caps =
            Capabilities { media: vec!["na_letter_8.5x11in".into(), "iso_a4_210x297mm".into()], ..Default::default() };
        let l = MediaSize::resolve("letter").unwrap();
        assert_eq!(match_media(&caps, &l).unwrap(), "na_letter_8.5x11in");
        let other =
            Capabilities { media: vec!["letter".into(), "custom_letter_216x279mm".into()], ..Default::default() };
        assert_eq!(match_media(&other, &l).unwrap(), "custom_letter_216x279mm");
    }

    #[test]
    fn supplies_and_state() {
        let mut g = Group::new(tag::PRINTER);
        g.attrs.push(Attribute::new("printer-state", Value::Enum(3)));
        g.attrs.push(Attribute::set("printer-state-reasons", vec![Value::Keyword("toner-low-warning".into())]));
        g.attrs.push(Attribute::set("marker-names", vec![Value::Name("Black".into()), Value::Name("Cyan".into())]));
        g.attrs.push(Attribute::set("marker-levels", vec![Value::Integer(8), Value::Integer(-3)]));
        g.attrs.push(Attribute::set("marker-low-levels", vec![Value::Integer(10), Value::Integer(10)]));
        g.attrs.push(Attribute::set("marker-colors", vec![Value::Name("#000000".into()), Value::Name("bogus".into())]));
        let s = parse_status(&g);
        assert_eq!(s.state, PrinterState::Idle);
        assert_eq!(s.supplies[0].level, Some(8));
        assert!(s.supplies[0].low);
        assert_eq!(s.supplies[1].level, None);
        assert_eq!(s.supplies[1].color, None);
        assert_eq!(s.supplies[0].color.as_deref(), Some("#000000"));
    }

    #[test]
    fn plain_ipp_needs_the_opt_in() {
        let u = PrinterUri::parse("ipp://10.0.0.1/ipp/print").unwrap();
        assert!(IppClient::new(u.clone(), TrustMode::Pinned(None), false).is_err());
        assert!(IppClient::new(u, TrustMode::Pinned(None), true).is_ok());
        let s = PrinterUri::parse("socket://10.0.0.1").unwrap();
        assert!(IppClient::new(s, TrustMode::Pinned(None), true).is_err());
    }
}
