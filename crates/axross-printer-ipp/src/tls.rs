//! IPPS: rustls with trust on first use. Printers present self-signed
//! certificates (no SAN, odd CNs, sometimes expired), so name and validity
//! checks cannot decide: the SHA-256 of the leaf certificate does (like
//! `known_hosts`). The handshake signature is still verified with the
//! certificate's key; only the chain, name and dates are replaced by the pin.
//! TLS 1.2 and 1.3 only, ring provider.

use crate::cert;
use crate::net::{TimedStream, map_io};
use axross_printer_core::error::{CertInfo, TrustError};
use axross_printer_core::{Error, Result};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, ClientConnection, DigitallySignedStruct, SignatureScheme, StreamOwned};
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};

/// What decides whether the certificate is accepted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrustMode {
    /// The pinned hash of this printer (None: not pinned yet, so unknown).
    Pinned(Option<String>),
    /// Accept exactly this fingerprint (the user confirmed it: dialog, or
    /// `--trust-fingerprint`).
    Accept(String),
    /// Accept anything (`--insecure-tls`, never stored).
    Insecure,
}

#[derive(Debug)]
struct Verifier {
    mode: TrustMode,
    algs: WebPkiSupportedAlgorithms,
    host: String,
    seen: Arc<Mutex<Option<CertInfo>>>,
}

impl ServerCertVerifier for Verifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        let digest = ring::digest::digest(&ring::digest::SHA256, end_entity.as_ref());
        let hex: String = digest.as_ref().iter().map(|b| format!("{b:02x}")).collect();
        let info = cert::summarize(end_entity.as_ref(), &self.host, hex.clone());
        *self.seen.lock().unwrap_or_else(|e| e.into_inner()) = Some(info);
        let ok = match &self.mode {
            TrustMode::Pinned(Some(p)) | TrustMode::Accept(p) => *p == hex,
            TrustMode::Pinned(None) => false,
            TrustMode::Insecure => true,
        };
        if ok {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General("certificate not trusted".into()))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algs.supported_schemes()
    }
}

pub type TlsStream = StreamOwned<ClientConnection, TimedStream>;

/// Run the handshake over `sock`. On a refused certificate the result is
/// [`Error::Trust`] with what the dialog needs.
pub fn connect(sock: TimedStream, host: &str, hostport: &str, mode: TrustMode) -> Result<TlsStream> {
    let provider: Arc<CryptoProvider> = Arc::new(rustls::crypto::ring::default_provider());
    let seen = Arc::new(Mutex::new(None));
    let verifier = Arc::new(Verifier {
        mode: mode.clone(),
        algs: provider.signature_verification_algorithms,
        host: hostport.to_string(),
        seen: seen.clone(),
    });
    let config = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .map_err(|e| Error::Local(format!("TLS: {e}")))?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    let name = ServerName::try_from(host.to_string())
        .or_else(|_| ServerName::try_from("printer.invalid".to_string()))
        .map_err(|_| Error::Usage(format!("bad host name {host:?}")))?;
    let mut conn = ClientConnection::new(Arc::new(config), name).map_err(|e| Error::Local(format!("TLS: {e}")))?;
    let mut sock = sock;
    while conn.is_handshaking() {
        if let Err(e) = conn.complete_io(&mut sock) {
            let info = seen.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some(info) = info {
                // did the certificate itself pass (it is the pinned or the
                // just-confirmed one)? Then the handshake failed for another
                // reason and offering to trust the same fingerprint again
                // would be wrong and useless: say what happened.
                let matches = match &mode {
                    TrustMode::Pinned(Some(p)) | TrustMode::Accept(p) => *p == info.sha256,
                    TrustMode::Pinned(None) => false,
                    TrustMode::Insecure => true,
                };
                if matches {
                    if matches!(mode, TrustMode::Insecure) {
                        return Err(Error::Unreachable(format!("TLS handshake with {hostport} failed: {e}")));
                    }
                    return Err(Error::Unreachable(format!(
                        "the printer's certificate matches ({}), but the TLS handshake failed: {} (a server that replays the certificate without its private key fails like this; or an old printer speaks only TLS 1.0/1.1)",
                        &info.sha256[..16.min(info.sha256.len())],
                        handshake_reason(&e)
                    )));
                }
                match &mode {
                    TrustMode::Pinned(Some(old)) => {
                        return Err(Error::Trust(TrustError::Changed { old_sha256: old.clone(), new: Box::new(info) }));
                    }
                    TrustMode::Pinned(None) | TrustMode::Accept(_) => {
                        return Err(Error::Trust(TrustError::Unknown(Box::new(info))));
                    }
                    TrustMode::Insecure => {}
                }
            }
            if e.kind() == std::io::ErrorKind::InvalidData || e.kind() == std::io::ErrorKind::Other {
                return Err(Error::Unreachable(format!(
                    "TLS handshake with {hostport} failed: {e} (an old printer may speak only TLS 1.0/1.1 or have a 1024-bit key; ipps needs TLS 1.2+)"
                )));
            }
            return Err(map_io(e, &format!("TLS handshake with {hostport}")));
        }
    }
    Ok(StreamOwned::new(conn, sock))
}

/// The text of a failed handshake (rustls errors travel inside an io error).
fn handshake_reason(e: &std::io::Error) -> String {
    let s = e.to_string();
    s.chars().filter(|c| !c.is_control()).take(200).collect()
}

/// A connection, plain or TLS, with the same read/write interface.
pub enum Conn {
    Plain(TimedStream),
    Tls(Box<TlsStream>),
}

impl Read for Conn {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Conn::Plain(s) => s.read(buf),
            Conn::Tls(s) => match s.read(buf) {
                // a peer that closes without close_notify (printers do): end of data
                Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(0),
                r => r,
            },
        }
    }
}

impl Write for Conn {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Conn::Plain(s) => s.write(buf),
            Conn::Tls(s) => s.write(buf),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Conn::Plain(s) => s.flush(),
            Conn::Tls(s) => s.flush(),
        }
    }
}

impl Conn {
    pub fn set_idle(&mut self, idle: Option<std::time::Duration>) {
        match self {
            Conn::Plain(s) => s.idle = idle,
            Conn::Tls(s) => s.sock.idle = idle,
        }
    }
}
