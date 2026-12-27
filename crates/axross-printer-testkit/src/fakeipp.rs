//! A fake IPP printer: HTTP + IPP on loopback, plain or TLS, with printer
//! attribute fixtures, a job table and failure modes (stall, garbage,
//! close early, auth, version refusal).

use axross_printer_ipp::codec::{self, Attribute, Group, Message, Value, tag};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Normal,
    /// Accept the connection, then never answer.
    Stall,
    /// Answer with bytes that are not HTTP.
    Garbage,
    /// Close right after the request head.
    CloseEarly,
    /// Answer HTTP 200 with an IPP body full of garbage.
    BadIpp,
    /// Answer every request with chunked encoding, one byte per chunk.
    TinyChunks,
}

#[derive(Clone, Debug)]
pub struct Job {
    pub id: i32,
    pub name: String,
    pub format: String,
    pub state: i32,
    pub attrs: Vec<Attribute>,
    pub data: Vec<u8>,
}

#[derive(Default)]
pub struct State {
    /// Take a document of any format (a printer that lists less than it prints).
    pub accept_any_format: bool,
    pub attrs: Vec<Attribute>,
    pub jobs: Vec<Job>,
    pub ops: Vec<u16>,
    pub mode: Mode,
    /// Refuse IPP 2.x with server-error-version-not-supported.
    pub only_v11: bool,
    /// Require `Authorization: Basic` with this value.
    pub require_auth: Option<String>,
    pub auth_headers: Vec<String>,
    /// Answer the next request with this IPP status.
    pub fail_next: Option<u16>,
    /// Answer the next job with 0x0001 (ignored or substituted attributes)
    /// and these attributes in the unsupported-attributes group.
    pub substitute_next: Option<Vec<Attribute>>,
    /// Answer the next request with a wrong request id.
    pub wrong_request_id_next: bool,
    /// Requests that carried `Expect: 100-continue`.
    pub expects: usize,
    /// Body bytes the fake read (a 401 before the body leaves it at 0).
    pub body_bytes: usize,
    /// Ignore `Expect` and wait for the body, as old firmware does.
    pub ignore_expect: bool,
    /// Answer `Expect` with 417 Expectation Failed.
    pub reject_expect: bool,
    /// Versions seen in requests.
    pub versions: Vec<(u8, u8)>,
    pub requests: usize,
}

pub struct FakeIpp {
    pub port: u16,
    pub state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    pub tls: bool,
}

fn kw(s: &str) -> Value {
    Value::Keyword(s.into())
}

/// The attributes of an IPP Everywhere colour duplex laser printer.
pub fn everywhere_attrs() -> Vec<Attribute> {
    let a = Attribute::new;
    let s = Attribute::set;
    vec![
        a("printer-make-and-model", Value::Text("Axross Test LaserJet 9000".into())),
        a("printer-info", Value::Text("Fake IPP printer".into())),
        a("printer-location", Value::Text("the test bench".into())),
        a("printer-uuid", Value::Uri("urn:uuid:00000000-1111-2222-3333-444444444444".into())),
        a("printer-device-id", Value::Text("MFG:Axross;MDL:Test LaserJet 9000;CMD:PDF,PWG,URF;CLS:PRINTER;".into())),
        s("ipp-versions-supported", vec![kw("1.1"), kw("2.0")]),
        s("ipp-features-supported", vec![kw("ipp-everywhere"), kw("airprint-1.7")]),
        s(
            "document-format-supported",
            vec![
                Value::MimeType("application/pdf".into()),
                Value::MimeType("image/pwg-raster".into()),
                Value::MimeType("image/urf".into()),
                Value::MimeType("image/jpeg".into()),
                Value::MimeType("application/octet-stream".into()),
            ],
        ),
        a("document-format-default", Value::MimeType("application/octet-stream".into())),
        a("document-format-preferred", Value::MimeType("application/pdf".into())),
        s(
            "operations-supported",
            vec![
                Value::Enum(2),
                Value::Enum(4),
                Value::Enum(8),
                Value::Enum(9),
                Value::Enum(10),
                Value::Enum(11),
                Value::Enum(0x3c),
            ],
        ),
        s(
            "pwg-raster-document-resolution-supported",
            vec![Value::Resolution(300, 300, 3), Value::Resolution(600, 600, 3)],
        ),
        s("pwg-raster-document-type-supported", vec![kw("sgray_8"), kw("srgb_8")]),
        s("urf-supported", vec![kw("V1.4"), kw("W8"), kw("SRGB24"), kw("RS300-600"), kw("DM1"), kw("CP1")]),
        s("print-color-mode-supported", vec![kw("auto"), kw("color"), kw("monochrome")]),
        s("sides-supported", vec![kw("one-sided"), kw("two-sided-long-edge"), kw("two-sided-short-edge")]),
        s("media-supported", vec![kw("iso_a4_210x297mm"), kw("na_letter_8.5x11in"), kw("iso_a5_148x210mm")]),
        s("media-ready", vec![kw("iso_a4_210x297mm")]),
        a("media-default", kw("iso_a4_210x297mm")),
        s("printer-resolution-supported", vec![Value::Resolution(600, 600, 3)]),
        s("print-quality-supported", vec![Value::Enum(3), Value::Enum(4), Value::Enum(5)]),
        a("copies-supported", Value::Range(1, 99)),
        a("page-ranges-supported", Value::Boolean(true)),
        a("printer-state", Value::Enum(3)),
        s("printer-state-reasons", vec![kw("none")]),
        a("printer-is-accepting-jobs", Value::Boolean(true)),
        s(
            "marker-names",
            vec![
                Value::Name("Black Toner".into()),
                Value::Name("Cyan Toner".into()),
                Value::Name("Magenta Toner".into()),
                Value::Name("Yellow Toner".into()),
            ],
        ),
        s("marker-levels", vec![Value::Integer(82), Value::Integer(54), Value::Integer(7), Value::Integer(31)]),
        s(
            "marker-colors",
            vec![
                Value::Name("#000000".into()),
                Value::Name("#00FFFF".into()),
                Value::Name("#FF00FF".into()),
                Value::Name("#FFFF00".into()),
            ],
        ),
        s("marker-types", vec![kw("toner"), kw("toner"), kw("toner"), kw("toner")]),
        s("marker-low-levels", vec![Value::Integer(10), Value::Integer(10), Value::Integer(10), Value::Integer(10)]),
        s("uri-authentication-supported", vec![kw("none")]),
        s("uri-security-supported", vec![kw("tls")]),
    ]
}

impl FakeIpp {
    pub fn start(tls: bool) -> FakeIpp {
        Self::start_with(tls, crate::CERT1, crate::KEY1)
    }

    pub fn start_with(tls: bool, cert: &'static [u8], key: &'static [u8]) -> FakeIpp {
        Self::start_inner(tls, cert, key, false)
    }

    /// A TLS printer that presents `cert` but signs with `key` (which is NOT
    /// the certificate's key): somebody who replays a pinned certificate
    /// without owning its private key.
    pub fn start_replaying(cert: &'static [u8], key: &'static [u8]) -> FakeIpp {
        Self::start_inner(true, cert, key, true)
    }

    fn start_inner(tls: bool, cert: &'static [u8], key: &'static [u8], mismatch: bool) -> FakeIpp {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let state = Arc::new(Mutex::new(State { attrs: everywhere_attrs(), ..Default::default() }));
        let stop = Arc::new(AtomicBool::new(false));
        let tls_cfg = tls.then(|| {
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            let c = rustls::pki_types::CertificateDer::from(cert.to_vec());
            let k = rustls::pki_types::PrivateKeyDer::Pkcs8(rustls::pki_types::PrivatePkcs8KeyDer::from(key.to_vec()));
            let b = rustls::ServerConfig::builder_with_provider(provider.clone())
                .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
                .unwrap()
                .with_no_client_auth();
            if mismatch {
                let signer = provider.key_provider.load_private_key(k).unwrap();
                let ck = rustls::sign::CertifiedKey::new(vec![c], signer);
                Arc::new(b.with_cert_resolver(Arc::new(Fixed(Arc::new(ck)))))
            } else {
                Arc::new(b.with_single_cert(vec![c], k).unwrap())
            }
        });
        let (st, sp) = (state.clone(), stop.clone());
        std::thread::spawn(move || {
            while !sp.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((s, _)) => {
                        let (st, cfg) = (st.clone(), tls_cfg.clone());
                        std::thread::spawn(move || {
                            let _ = s.set_nonblocking(false);
                            let _ = s.set_read_timeout(Some(Duration::from_secs(30)));
                            let _ = handle(s, st, cfg);
                        });
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(5)),
                }
            }
        });
        FakeIpp { port, state, stop, tls }
    }

    pub fn uri(&self) -> String {
        format!("{}://127.0.0.1:{}/ipp/print", if self.tls { "ipps" } else { "ipp" }, self.port)
    }

    pub fn set_mode(&self, m: Mode) {
        self.state.lock().unwrap().mode = m;
    }

    pub fn jobs(&self) -> Vec<Job> {
        self.state.lock().unwrap().jobs.clone()
    }

    /// Say who this printer is: the `printer-uuid` and the serial number in
    /// the Device ID (`SN:`).
    pub fn set_identity(&self, uuid: &str, serial: &str) {
        let mut st = self.state.lock().unwrap();
        st.attrs.retain(|a| a.name != "printer-uuid" && a.name != "printer-device-id");
        st.attrs.push(Attribute::new("printer-uuid", Value::Uri(format!("urn:uuid:{uuid}"))));
        st.attrs.push(Attribute::new(
            "printer-device-id",
            Value::Text(format!("MFG:Axross;MDL:Test LaserJet 9000;CMD:PDF,PWG,URF;CLS:PRINTER;SN:{serial};")),
        ));
    }

    /// Requests answered so far.
    pub fn requests(&self) -> usize {
        self.state.lock().unwrap().requests
    }

    pub fn sha256_of_cert1() -> String {
        sha_hex(crate::CERT1)
    }
}

/// A resolver that hands out one certified key without checking that the key
/// belongs to the certificate.
#[derive(Debug)]
struct Fixed(Arc<rustls::sign::CertifiedKey>);

impl rustls::server::ResolvesServerCert for Fixed {
    fn resolve(&self, _hello: rustls::server::ClientHello<'_>) -> Option<Arc<rustls::sign::CertifiedKey>> {
        Some(self.0.clone())
    }
}

pub fn sha_hex(der: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, der).as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

impl Drop for FakeIpp {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

trait Rw: Read + Write {}
impl<T: Read + Write> Rw for T {}

fn handle(tcp: TcpStream, st: Arc<Mutex<State>>, tls: Option<Arc<rustls::ServerConfig>>) -> std::io::Result<()> {
    let mut s: Box<dyn Rw> = match tls {
        Some(cfg) => {
            let conn = rustls::ServerConnection::new(cfg).map_err(|e| std::io::Error::other(e.to_string()))?;
            Box::new(rustls::StreamOwned::new(conn, tcp))
        }
        None => Box::new(tcp),
    };
    let mode = st.lock().unwrap().mode.clone();
    if mode == Mode::Stall {
        std::thread::sleep(Duration::from_secs(120));
        return Ok(());
    }
    let mut r = BufReader::new(&mut s);
    // request head
    let mut head = Vec::new();
    loop {
        let mut line = String::new();
        if r.read_line(&mut line)? == 0 {
            return Ok(());
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
        head.push(line);
        if head.len() > 100 {
            return Ok(());
        }
    }
    if mode == Mode::CloseEarly {
        return Ok(());
    }
    let hdr = |n: &str| {
        head.iter().find_map(|l| {
            l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case(n)).map(|(_, v)| v.trim().to_string())
        })
    };
    {
        let mut g = st.lock().unwrap();
        g.requests += 1;
        if let Some(a) = hdr("authorization") {
            g.auth_headers.push(a);
        }
    }
    // `Expect: 100-continue`: the answer before the body (RFC 9110 10.1.1)
    if hdr("expect").is_some_and(|v| v.eq_ignore_ascii_case("100-continue")) {
        let (ignore, reject, auth) = {
            let mut g = st.lock().unwrap();
            g.expects += 1;
            (g.ignore_expect, g.reject_expect, g.require_auth.clone())
        };
        if reject {
            r.get_mut()
                .write_all(b"HTTP/1.1 417 Expectation Failed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
            return Ok(());
        }
        if !ignore {
            if let Some(want) = auth
                && hdr("authorization").as_deref() != Some(want.as_str())
            {
                r.get_mut().write_all(b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"printer\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
                return Ok(());
            }
            r.get_mut().write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
        }
    }
    // body
    let mut body = Vec::new();
    if hdr("transfer-encoding").is_some_and(|v| v.contains("chunked")) {
        loop {
            let mut l = String::new();
            r.read_line(&mut l)?;
            let n = usize::from_str_radix(l.trim().split(';').next().unwrap_or("0"), 16).unwrap_or(0);
            if n == 0 {
                let mut l = String::new();
                r.read_line(&mut l)?;
                break;
            }
            let mut c = vec![0u8; n];
            r.read_exact(&mut c)?;
            body.extend(c);
            let mut crlf = [0u8; 2];
            r.read_exact(&mut crlf)?;
        }
    } else if let Some(n) = hdr("content-length").and_then(|v| v.parse::<usize>().ok()) {
        body = vec![0u8; n];
        r.read_exact(&mut body)?;
    }
    st.lock().unwrap().body_bytes += body.len();
    drop(r);
    if mode == Mode::Garbage {
        s.write_all(b"\x00\x01garbage that is not http\r\n\r\n")?;
        return Ok(());
    }
    let auth_needed = st.lock().unwrap().require_auth.clone();
    if let Some(want) = auth_needed
        && hdr("authorization").as_deref() != Some(want.as_str())
    {
        s.write_all(b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"printer\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
        return Ok(());
    }
    let answer: Vec<u8> = if mode == Mode::BadIpp {
        let mut v = vec![2, 0, 0, 0, 0, 0, 0, 1, 1];
        v.extend_from_slice(&[0x44, 0xff, 0xff, 1, 2, 3]);
        v
    } else {
        match codec::decode(&body) {
            Ok(req) => codec::encode(&respond(&st, req)).unwrap_or_default(),
            Err(_) => codec::encode(&status_msg((2, 0), 0x0400, 0)).unwrap(),
        }
    };
    if mode == Mode::TinyChunks {
        s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/ipp\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n")?;
        for b in &answer {
            s.write_all(b"1\r\n")?;
            s.write_all(&[*b])?;
            s.write_all(b"\r\n")?;
        }
        s.write_all(b"0\r\n\r\n")?;
        return Ok(());
    }
    s.write_all(
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/ipp\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            answer.len()
        )
        .as_bytes(),
    )?;
    s.write_all(&answer)?;
    s.flush()?;
    Ok(())
}

fn status_msg(version: (u8, u8), code: u16, id: u32) -> Message {
    let mut g = Group::new(tag::OPERATION);
    g.attrs.push(Attribute::new("attributes-charset", Value::Charset("utf-8".into())));
    g.attrs.push(Attribute::new("attributes-natural-language", Value::NaturalLanguage("en".into())));
    if code >= 0x0400 {
        g.attrs.push(Attribute::new("status-message", Value::Text(codec::status_name(code).into())));
    }
    Message { version, code, request_id: id, groups: vec![g], data: vec![] }
}

fn job_group(j: &Job, full: bool) -> Group {
    let mut g = Group::new(tag::JOB);
    g.attrs.push(Attribute::new("job-id", Value::Integer(j.id)));
    g.attrs.push(Attribute::new("job-state", Value::Enum(j.state)));
    g.attrs.push(Attribute::set(
        "job-state-reasons",
        vec![kw(if j.state == 9 { "job-completed-successfully" } else { "none" })],
    ));
    if full {
        g.attrs.push(Attribute::new("job-name", Value::Name(j.name.clone())));
        g.attrs.push(Attribute::new("job-originating-user-name", Value::Name("tester".into())));
        g.attrs.push(Attribute::new("job-k-octets", Value::Integer((j.data.len() / 1024) as i32)));
        g.attrs.push(Attribute::new("job-impressions-completed", Value::Integer(if j.state == 9 { 1 } else { 0 })));
    }
    g
}

fn respond(st: &Arc<Mutex<State>>, req: Message) -> Message {
    let mut s = st.lock().unwrap();
    s.ops.push(req.code);
    s.versions.push(req.version);
    if s.only_v11 && req.version.0 >= 2 {
        return status_msg((1, 1), 0x0503, req.request_id);
    }
    if std::mem::take(&mut s.wrong_request_id_next) {
        return status_msg(req.version, 0, req.request_id.wrapping_add(7));
    }
    if let Some(code) = s.fail_next.take() {
        return status_msg(req.version, code, req.request_id);
    }
    let op = req.group(tag::OPERATION);
    let attr_str = |n: &str| op.and_then(|g| g.str(n)).map(str::to_string);
    let mut m = status_msg(req.version, 0, req.request_id);
    match req.code {
        0x000b => {
            let wanted: Vec<String> = op.map(|g| g.strings("requested-attributes")).unwrap_or_default();
            let mut g = Group::new(tag::PRINTER);
            for a in &s.attrs {
                if wanted.is_empty() || wanted.iter().any(|w| w == &a.name || w == "all") {
                    g.attrs.push(a.clone());
                }
            }
            m.groups.push(g);
        }
        0x0004 | 0x0002 => {
            let format = attr_str("document-format").unwrap_or_else(|| "application/octet-stream".into());
            let supported: Vec<String> = s
                .attrs
                .iter()
                .find(|a| a.name == "document-format-supported")
                .map(|a| a.values.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
                .unwrap_or_default();
            if !s.accept_any_format && !supported.contains(&format) {
                return status_msg(req.version, 0x040a, req.request_id);
            }
            if req.code == 0x0004 {
                return m;
            }
            let id = s.jobs.len() as i32 + 1;
            let attrs = req.group(tag::JOB).map(|g| g.attrs.clone()).unwrap_or_default();
            let job = Job {
                id,
                name: attr_str("job-name").unwrap_or_default(),
                format,
                state: 9,
                attrs,
                data: req.data.clone(),
            };
            if let Some(attrs) = s.substitute_next.take() {
                m.code = 0x0001;
                let mut g = Group::new(tag::UNSUPPORTED);
                g.attrs = attrs;
                m.groups.push(g);
            }
            m.groups.push(job_group(&job, false));
            s.jobs.push(job);
        }
        0x000a => {
            let completed = op.and_then(|g| g.str("which-jobs")) == Some("completed");
            for j in &s.jobs {
                if (j.state >= 7) == completed {
                    m.groups.push(job_group(j, true));
                }
            }
        }
        0x0009 | 0x0008 => {
            let id = op.and_then(|g| g.int("job-id")).unwrap_or(0);
            match s.jobs.iter_mut().find(|j| j.id == id) {
                None => return status_msg(req.version, 0x0406, req.request_id),
                Some(j) => {
                    if req.code == 0x0008 {
                        j.state = 7;
                    } else {
                        let g = job_group(j, true);
                        m.groups.push(g);
                    }
                }
            }
        }
        0x003c => {}
        _ => return status_msg(req.version, 0x0501, req.request_id),
    }
    m
}
