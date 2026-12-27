//! The context of one operation: where the store is, who may cancel it, the
//! time budgets, and what the user has decided about trust and credentials.

use axross_printer_core::store::{SavedPrinter, Store};
use axross_printer_core::{CancelToken, Error, PrinterUri, Result, Scheme};
use axross_printer_ipp::{IppClient, TrustMode};
use std::time::Duration;

/// What the passthrough scanner does with a ready-made file (docs/SCANNER.md).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ScanPolicy {
    /// The scanner does not run: nothing is checked, nothing is said.
    Off,
    /// The default. The scanner runs and its findings are a warning (an
    /// `Event::ScanWarning`); the file is sent.
    #[default]
    Warn,
    /// Opt-in: named printer-control operations are refused and code that
    /// cannot be checked needs the per-job agreement (`allow_dynamic_ps`).
    Strict,
}

impl ScanPolicy {
    /// The policy of the settings file.
    pub fn of(s: &axross_printer_core::Settings) -> ScanPolicy {
        if s.strict_scan {
            ScanPolicy::Strict
        } else if s.scan_warnings {
            ScanPolicy::Warn
        } else {
            ScanPolicy::Off
        }
    }
}

#[derive(Clone)]
pub struct Ctx {
    pub store: std::sync::Arc<StoreHandle>,
    pub cancel: CancelToken,
    /// Time budget of one network request.
    pub timeout: Duration,
    /// Time budget of sending one job (and rendering it).
    pub job_budget: Duration,
    /// The user confirmed this certificate fingerprint (hex) for this printer.
    pub trust_fingerprint: Option<String>,
    /// The user explicitly agreed to replace a changed pin.
    pub replace_pin: bool,
    /// `--insecure-tls`: accept any certificate for this one command.
    pub insecure_tls: bool,
    pub auth: Option<(String, String)>,
    /// What the scanner does with ready-made files (from the settings file;
    /// the CLI's flags and the GUI's choices override it).
    pub scan: ScanPolicy,
    /// Strict mode only (`--allow-printer-control`): passthrough files may
    /// carry PJL/PS control. No effect in the other modes.
    pub allow_printer_control: bool,
    /// Set when `settings.toml` was damaged and was not used as it is: the program says so.
    pub settings_warning: Option<String>,
    /// Strict mode only (`--allow-dynamic-ps`, or the GUI's confirmation):
    /// this job may carry PostScript that runs code the scanner cannot check.
    /// Named device operations stay refused. No effect in the other modes.
    pub allow_dynamic_ps: bool,
    pub snmp_community: String,
    /// Most bytes of encoded output one job may produce (rendered jobs).
    pub max_output: u64,
    /// Most pages one rendered job may have.
    pub max_pages: usize,
}

/// A store path (the `Store` itself holds only a path, but is not `Clone`).
pub struct StoreHandle(pub std::path::PathBuf);

impl StoreHandle {
    pub fn store(&self) -> Store {
        Store::at(&self.0)
    }
}

impl Ctx {
    pub fn new(store: &Store) -> Ctx {
        // a damaged settings file never relaxes anything: see Store::load_settings_safe
        let loaded = store.load_settings_safe();
        Ctx {
            store: std::sync::Arc::new(StoreHandle(store.dir().to_path_buf())),
            cancel: CancelToken::new(),
            timeout: Duration::from_secs(15),
            job_budget: Duration::from_secs(600),
            trust_fingerprint: None,
            replace_pin: false,
            insecure_tls: false,
            auth: None,
            scan: ScanPolicy::of(&loaded.settings),
            settings_warning: loaded.warning,
            allow_printer_control: false,
            allow_dynamic_ps: false,
            snmp_community: "public".into(),
            max_output: 1 << 30,
            max_pages: 2000,
        }
    }

    pub fn store(&self) -> Store {
        self.store.store()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PrinterSpec {
    pub name: String,
    pub uri: PrinterUri,
    pub saved: SavedPrinter,
}

/// A saved name, or an address.
pub fn resolve(store: &Store, arg: &str) -> Result<PrinterSpec> {
    if let Some(p) = store.find(arg)? {
        let uri = p.parsed_uri()?;
        return Ok(PrinterSpec { name: p.name.clone(), uri, saved: p });
    }
    if arg.contains("://") {
        let uri = PrinterUri::parse(arg)?;
        let saved = SavedPrinter { name: arg.to_string(), uri: uri.to_string(), ..Default::default() };
        return Ok(PrinterSpec { name: arg.to_string(), uri, saved });
    }
    Err(Error::Usage(format!(
        "no saved printer {arg:?} and not an address (see `axross-printer printers`, `discover`)"
    )))
}

impl PrinterSpec {
    pub fn is_ipp(&self) -> bool {
        matches!(self.uri.scheme, Scheme::Ipp | Scheme::Ipps)
    }

    /// An IPP client with the trust decision of this context applied.
    pub fn ipp_client(&self, ctx: &Ctx) -> Result<(IppClient, Option<String>)> {
        let hostport = self.uri.authority();
        let store = ctx.store();
        let pinned = store.pin(&hostport)?;
        let (mode, to_pin) = if ctx.insecure_tls {
            (TrustMode::Insecure, None)
        } else if let Some(fp) = &ctx.trust_fingerprint {
            match &pinned {
                Some(p) if p != fp && !ctx.replace_pin => (TrustMode::Pinned(Some(p.clone())), None),
                _ => (TrustMode::Accept(fp.clone()), Some(fp.clone())),
            }
        } else {
            (TrustMode::Pinned(pinned), None)
        };
        let mut c = IppClient::new(self.uri.clone(), mode, self.saved.allow_plain_ipp)?;
        c.cancel = ctx.cancel.clone();
        c.timeout = ctx.timeout;
        c.auth = ctx.auth.clone();
        Ok((c, to_pin))
    }

    /// Run an IPP operation; a certificate the user just confirmed is pinned
    /// once it has carried a successful request.
    pub fn with_ipp<T>(&self, ctx: &Ctx, f: impl FnOnce(&IppClient) -> Result<T>) -> Result<T> {
        let (c, to_pin) = self.ipp_client(ctx)?;
        let r = f(&c)?;
        if let Some(fp) = to_pin {
            // the job went through: failing to write the pin must not make the
            // caller print it again; the next job asks for trust once more
            if let Err(e) = ctx.store().set_pin(&self.uri.authority(), &fp) {
                log::warn!("the certificate was accepted but could not be saved: {e}");
            }
        }
        Ok(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolving() {
        let d = std::env::temp_dir().join(format!("axp-ctx-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let s = Store::at(&d);
        s.upsert(SavedPrinter { name: "office".into(), uri: "socket://10.1.1.1".into(), ..Default::default() })
            .unwrap();
        assert_eq!(resolve(&s, "office").unwrap().uri.port, 9100);
        assert_eq!(resolve(&s, "ipps://p.local/ipp/print").unwrap().uri.scheme, Scheme::Ipps);
        assert!(matches!(resolve(&s, "nope"), Err(Error::Usage(_))));
        let _ = std::fs::remove_dir_all(&d);
    }
}
