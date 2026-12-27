//! Test support: an App over a temporary store, fake printers on loopback,
//! and helpers that wait for the worker's answers without ever blocking
//! longer than a bound.

use crate::app::App;
use crate::worker;
use axross_printer_core::Language;
use axross_printer_core::store::{SavedPrinter, Store};
use std::time::{Duration, Instant};

pub struct Rig {
    pub dir: std::path::PathBuf,
    /// Where the check for other protocols looks (nothing, until a test says).
    pub ports: std::cell::RefCell<axross_printer_engine::upgrade::ProbePorts>,
}

impl Rig {
    pub fn new(tag: &str) -> Rig {
        // (the tests compare English texts; the language is a process-wide setting)
        axross_printer_core::use_english_for_tests();
        let dir = std::env::temp_dir().join(format!("axp-gui-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let closed = axross_printer_engine::upgrade::ProbePorts { ipps: vec![1], ipp: 1, raw: 1, lpd: 1, snmp: 1 };
        Rig { dir, ports: std::cell::RefCell::new(closed) }
    }

    pub fn store(&self) -> Store {
        Store::at(&self.dir.join("cfg"))
    }

    pub fn save(&self, name: &str, uri: &str, f: impl FnOnce(&mut SavedPrinter)) {
        let mut p = SavedPrinter {
            name: name.into(),
            uri: uri.into(),
            allow_plain_ipp: uri.starts_with("ipp://"),
            ..Default::default()
        };
        f(&mut p);
        self.store().upsert(p).unwrap();
    }

    pub fn save_raw(&self, name: &str, uri: &str, lang: Language) {
        self.save(name, uri, |p| {
            p.language = Some(lang);
            p.snmp = false;
            p.pjl = true;
        });
    }

    pub fn file(&self, name: &str, data: &[u8]) -> String {
        let p = self.dir.join(name);
        std::fs::write(&p, data).unwrap();
        p.to_string_lossy().into_owned()
    }

    pub fn app(&self, ctx: &egui::Context) -> App {
        self.app_with_fs(ctx, std::sync::Arc::new(crate::fsops::RealFs))
    }

    /// An App whose file browser reads folders through `fs`.
    pub fn app_with_fs(&self, ctx: &egui::Context, fs: std::sync::Arc<dyn crate::fsops::Fs>) -> App {
        let w = worker::start_with(ctx.clone(), self.dir.join("cfg"), self.ports.borrow().clone());
        let mut a = App::with_fs(ctx, w, self.dir.join("cfg"), fs);
        // the tests do not poll in the background unless they want to
        a.poll_every = Duration::from_secs(3600);
        a
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Wait (at most `secs`) until `cond` holds, stepping `step` every 10 ms.
pub fn until(secs: u64, mut step: impl FnMut(), mut cond: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        step();
        if cond() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}
