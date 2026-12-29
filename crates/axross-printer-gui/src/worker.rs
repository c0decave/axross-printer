//! Everything slow happens here, never on the window's thread: sockets, USB,
//! files, rendering. The window sends a [`Req`] and gets a [`Res`] back
//! through a channel; each result asks for a repaint. Every request runs on a
//! thread of its own with the engine's own time budgets, and a print job has
//! a cancel token the window can pull.

use axross_printer_core::caps::{Capabilities, JobInfo, PrinterStatus};
use axross_printer_core::store::{SavedPrinter, Store};
use axross_printer_core::{Error, JobOptions};
use axross_printer_discover::Discovered;
use axross_printer_engine::history::Entry;
use axross_printer_engine::{Ctx, Event, JobResult, PrinterInfo, resolve};
use axross_printer_raster::Page;
use axross_printer_usb::UsbPrinter;
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// What the user decided about a certificate, carried with a request so it
/// can be sent again after the dialog.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Trust {
    pub fingerprint: Option<String>,
    pub replace: bool,
}

#[derive(Clone, Debug)]
pub struct PrintReq {
    pub job: u64,
    pub printer: String,
    pub path: String,
    pub opts: JobOptions,
    /// The user agreed, in the dialog, that the printer runs PostScript from
    /// this one file that the scanner could not check.
    pub allow_dynamic_ps: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpgradeChoice {
    NotNow(String),
    Never,
    NoProbe(bool),
    Revert,
}

pub enum Req {
    ListPrinters,
    /// Capabilities and status.
    Info {
        printer: String,
        trust: Trust,
    },
    /// Status only (the list's dots and bars).
    Status {
        printer: String,
    },
    Discover,
    /// Ask an address what it is (add flow). `allow_plain`: the user opted in.
    Probe {
        addr: String,
        allow_plain: bool,
        trust: Trust,
    },
    Save(Box<SavedPrinter>),
    Remove(String),
    Print {
        req: PrintReq,
        trust: Trust,
    },
    CancelJob(u64),
    Preview {
        id: u64,
        path: String,
        printer: Option<String>,
        caps: Option<Box<Capabilities>>,
        opts: Box<JobOptions>,
        page: u32,
    },
    Plan {
        id: u64,
        path: String,
        printer: String,
        caps: Option<Box<Capabilities>>,
        opts: Box<JobOptions>,
    },
    Jobs {
        printer: String,
        trust: Trust,
    },
    CancelPrinterJob {
        printer: String,
        id: u32,
        trust: Trust,
    },
    Identify {
        printer: String,
        trust: Trust,
    },
    ListDir(String),
    /// Look for a better protocol of the same printer (after a successful
    /// connection). `hints`: what discovery knows. `trust`: the certificate the
    /// user confirmed for the IPPS endpoint (`host:port`, sha256).
    Upgrade {
        printer: String,
        hints: Vec<Discovered>,
        force: bool,
        trust: Option<(String, String)>,
    },
    /// Switch to a better protocol the probe found (an IPPS certificate seen
    /// for the first time comes back as a trust question).
    Switch {
        printer: String,
        target: String,
        trust: Trust,
    },
    /// "Not now" / "Never for this printer" / "do not probe" / back to the earlier address.
    UpgradeChoice {
        printer: String,
        choice: UpgradeChoice,
    },
    LoadSettings,
    SaveSettings(axross_printer_core::Settings),
    History,
    ClearHistory,
    /// Jobs the last run did not finish: noted in the history, and said once.
    TakeInterrupted,
}

pub enum Res {
    Printers(Result<Vec<SavedPrinter>, Error>),
    Info {
        printer: String,
        result: Result<Box<PrinterInfo>, Error>,
    },
    Status {
        printer: String,
        result: Result<PrinterStatus, Error>,
    },
    Discovered(Vec<Discovered>),
    DiscoverDone(Option<String>),
    Usb(Vec<UsbPrinter>),
    Probed {
        addr: String,
        result: Result<Box<(PrinterInfo, SavedPrinter)>, Error>,
    },
    Saved(Result<String, Error>),
    Removed(String),
    Event {
        job: u64,
        ev: Event,
    },
    JobDone {
        job: u64,
        printer: String,
        result: Result<JobResult, Error>,
    },
    Preview {
        id: u64,
        result: Result<(Page, u32), Error>,
    },
    Plan {
        id: u64,
        result: Result<String, Error>,
    },
    Jobs {
        printer: String,
        result: Result<Vec<JobInfo>, Error>,
    },
    Done {
        what: String,
        result: Result<(), Error>,
    },
    Dir {
        path: String,
        entries: Result<Vec<DirEntry>, String>,
    },
    History(Vec<Entry>),
    Interrupted(Vec<axross_printer_core::store::InterruptedJob>),
    Settings(Result<axross_printer_core::Settings, Error>),
    /// What the check for a better protocol found.
    Advice {
        printer: String,
        result: Result<axross_printer_engine::upgrade::Advice, Error>,
    },
    Switched {
        printer: String,
        /// What was to be switched to: a certificate question goes on with it.
        target: String,
        result: Result<SavedPrinter, Error>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirEntry {
    pub name: String,
    pub dir: bool,
    pub size: u64,
}

pub struct Worker {
    pub tx: Sender<Req>,
    pub rx: Receiver<Res>,
}

type Cancels = Arc<Mutex<HashMap<u64, axross_printer_core::CancelToken>>>;

/// The slot of the running preview in the cancel table (a job id is never this).
const PREVIEW_KEY: u64 = u64::MAX;

fn ctx_for(store: &Store, trust: &Trust, cancel: Option<axross_printer_core::CancelToken>) -> Ctx {
    let mut c = Ctx::new(store);
    c.timeout = Duration::from_secs(8);
    c.trust_fingerprint = trust.fingerprint.clone();
    c.replace_pin = trust.replace;
    if let Some(t) = cancel {
        c.cancel = t;
    }
    c
}

/// "Send files as they are when possible": the setting, or the printer's own choice.
fn with_as_is_default(store: &Store, spec: &axross_printer_engine::PrinterSpec, opts: &JobOptions) -> JobOptions {
    let mut o = opts.clone();
    if !o.as_is {
        o.as_is_when_possible =
            axross_printer_engine::plan::as_is_preferred(&store.load_settings_safe().settings, &spec.saved);
    }
    o
}

/// Start the worker: a dispatcher thread that gives each request its own
/// thread, so one slow printer never holds up another.
pub fn start(egui_ctx: egui::Context, store_dir: std::path::PathBuf) -> Worker {
    start_with(egui_ctx, store_dir, axross_printer_engine::upgrade::ProbePorts::from_env())
}

/// The same, with the ports the check for other protocols asks (the tests
/// point them at fake printers).
pub fn start_with(
    egui_ctx: egui::Context,
    store_dir: std::path::PathBuf,
    ports: axross_printer_engine::upgrade::ProbePorts,
) -> Worker {
    let (tx, req_rx) = channel::<Req>();
    let (res_tx, rx) = channel::<Res>();
    let cancels: Cancels = Arc::new(Mutex::new(HashMap::new()));
    std::thread::Builder::new()
        .name("printer-dispatch".into())
        .spawn(move || {
            axross_printer_diag::register_thread();
            while let Ok(req) = req_rx.recv() {
                let (res_tx, egui_ctx, dir, cancels, ports) =
                    (res_tx.clone(), egui_ctx.clone(), store_dir.clone(), cancels.clone(), ports.clone());
                let name = match &req {
                    Req::Print { .. } => "printer-job",
                    Req::Preview { .. } => "printer-preview",
                    Req::Discover => "printer-discover",
                    Req::Upgrade { .. } => "printer-upgrade",
                    _ => "printer-req",
                };
                // what the window waits for, should the thread not start: it gets an answer
                let on_fail: Option<Res> = match &req {
                    Req::Print { req, .. } => Some(Res::JobDone {
                        job: req.job,
                        printer: req.printer.clone(),
                        result: Err(Error::Local(t!("gui.err.no_worker_job"))),
                    }),
                    Req::Preview { id, .. } => {
                        Some(Res::Preview { id: *id, result: Err(Error::Local(t!("gui.err.no_worker_preview"))) })
                    }
                    _ => None,
                };
                let (fail_tx, fail_ctx) = (res_tx.clone(), egui_ctx.clone());
                #[cfg(test)]
                let no_thread = matches!(&req, Req::Print { req, .. } if req.path.contains("axp-nospawn"));
                #[cfg(not(test))]
                let no_thread = false;
                let r = if no_thread {
                    Err(std::io::Error::other("no thread (test)"))
                } else {
                    std::thread::Builder::new().name(name.into()).spawn(move || {
                        axross_printer_diag::register_thread();
                        let send = |r: Res| {
                            let _ = res_tx.send(r);
                            egui_ctx.request_repaint();
                        };
                        handle(req, &Store::at(&dir), &send, &cancels, &ports);
                    })
                };
                if let Err(e) = r {
                    log::error!("cannot start a worker thread: {e}");
                    if let Some(r) = on_fail {
                        let _ = fail_tx.send(r);
                        fail_ctx.request_repaint();
                    }
                }
            }
        })
        .expect("dispatcher thread");
    Worker { tx, rx }
}

fn handle(
    req: Req,
    store: &Store,
    send: &dyn Fn(Res),
    cancels: &Cancels,
    ports: &axross_printer_engine::upgrade::ProbePorts,
) {
    match req {
        Req::ListPrinters => send(Res::Printers(store.load().map(|c| c.printers))),
        Req::Info { printer, trust } => {
            let ctx = ctx_for(store, &trust, None);
            let result =
                resolve(store, &printer).and_then(|s| axross_printer_engine::printer_info(&s, &ctx)).map(Box::new);
            note_failure(store, &printer, result.as_ref().err());
            send(Res::Info { printer, result });
        }
        Req::Status { printer } => {
            let ctx = ctx_for(store, &Trust::default(), None);
            let result = resolve(store, &printer).and_then(|s| axross_printer_engine::printer_status(&s, &ctx));
            note_failure(store, &printer, result.as_ref().err());
            send(Res::Status { printer, result });
        }
        Req::Discover => {
            let usb = axross_printer_usb::list();
            send(Res::Usb(usb));
            let cancel = axross_printer_core::CancelToken::new();
            let mut last = 0usize;
            let r = axross_printer_discover::browse(Duration::from_secs(5), &cancel, |l| {
                last = l.len();
                send(Res::Discovered(l.to_vec()));
            });
            match r {
                Ok(l) => {
                    send(Res::Discovered(l));
                    send(Res::DiscoverDone(None));
                }
                Err(e) => send(Res::DiscoverDone(Some(e.to_string()))),
            }
        }
        Req::Probe { addr, allow_plain, trust } => {
            let ctx = ctx_for(store, &trust, None);
            let result = (|| {
                let mut spec = resolve(store, &addr)?;
                spec.saved.allow_plain_ipp = allow_plain;
                spec.saved.snmp = true;
                let info = axross_printer_engine::probe_printer(&spec, &ctx)?;
                let mut saved = spec.saved.clone();
                saved.name = String::new();
                saved.uri = spec.uri.to_string();
                Ok(Box::new((info, saved)))
            })();
            send(Res::Probed { addr, result });
        }
        Req::Save(p) => {
            let name = p.name.clone();
            send(Res::Saved(store.upsert(*p).map(|_| name)));
        }
        Req::Remove(n) => {
            let _ = store.remove(&n);
            send(Res::Removed(n));
        }
        Req::Print { req, trust } => {
            let token = axross_printer_core::CancelToken::new();
            cancels.lock().unwrap_or_else(|e| e.into_inner()).insert(req.job, token.clone());
            let mut ctx = ctx_for(store, &trust, Some(token));
            ctx.allow_dynamic_ps = req.allow_dynamic_ps;
            ctx.job_budget = Duration::from_secs(900);
            let job = req.job;
            let result = resolve(store, &req.printer).and_then(|s| {
                let mut ev = |e: Event| send(Res::Event { job, ev: e });
                let opts = with_as_is_default(store, &s, &req.opts);
                axross_printer_engine::run::print_file(&s, &req.path, &opts, &ctx, false, &mut ev)
            });
            cancels.lock().unwrap_or_else(|e| e.into_inner()).remove(&job);
            note_failure(store, &req.printer, result.as_ref().err());
            send(Res::JobDone { job, printer: req.printer, result });
        }
        Req::CancelJob(j) => {
            if let Some(t) = cancels.lock().unwrap_or_else(|e| e.into_inner()).get(&j) {
                t.cancel();
            }
        }
        Req::Preview { id, path, printer, caps, opts, page } => {
            // a newer preview replaces the one still rendering (it is told to stop at its next look)
            let token = axross_printer_core::CancelToken::new();
            if let Some(old) = cancels.lock().unwrap_or_else(|e| e.into_inner()).insert(PREVIEW_KEY, token.clone()) {
                old.cancel();
            }
            let ctx = ctx_for(store, &Trust::default(), Some(token));
            let spec = printer.as_deref().and_then(|p| resolve(store, p).ok());
            // (the preview shows our own rendering; a file sent as it is has no other picture)
            let opts = Box::new(JobOptions { as_is: false, ..*opts });
            let result =
                axross_printer_engine::run::preview(&path, spec.as_ref(), caps.as_deref(), &opts, page, 900, &ctx);
            send(Res::Preview { id, result });
        }
        Req::Plan { id, path, printer, caps, opts } => {
            let result = (|| {
                let spec = resolve(store, &printer)?;
                let mut head = vec![0u8; 4096];
                let n = {
                    use std::io::Read;
                    let mut f = std::fs::File::open(&path).map_err(|e| Error::Local(format!("{path}: {e}")))?;
                    f.read(&mut head).map_err(Error::from)?
                };
                head.truncate(n);
                let kind = axross_printer_render::sniff(&head);
                let opts = with_as_is_default(store, &spec, &opts);
                let p = axross_printer_engine::plan_job(&spec, caps.as_deref(), kind, &opts)?;
                let mut s = p.describe();
                for n in &p.notes {
                    s.push_str(&format!(" ({n})"));
                }
                for w in &p.warnings {
                    s.push_str(&format!("\n{}: {w}", t!("cli.msg.warning")));
                }
                Ok(s)
            })();
            send(Res::Plan { id, result });
        }
        Req::Jobs { printer, trust } => {
            let ctx = ctx_for(store, &trust, None);
            let result = resolve(store, &printer).and_then(|s| axross_printer_engine::jobs(&s, &ctx, true));
            send(Res::Jobs { printer, result });
        }
        Req::CancelPrinterJob { printer, id, trust } => {
            let ctx = ctx_for(store, &trust, None);
            let result = resolve(store, &printer).and_then(|s| axross_printer_engine::cancel_job(&s, &ctx, id));
            send(Res::Done { what: t!("gui.done.cancel", id = id, printer = printer.as_str()), result });
        }
        Req::Identify { printer, trust } => {
            let ctx = ctx_for(store, &trust, None);
            let result = resolve(store, &printer).and_then(|s| axross_printer_engine::identify(&s, &ctx));
            send(Res::Done { what: t!("gui.done.identify", printer = printer.as_str()), result });
        }
        Req::ListDir(path) => {
            let entries = (|| {
                let mut v = Vec::new();
                for e in std::fs::read_dir(&path).map_err(|e| format!("{path}: {e}"))?.take(5000) {
                    let Ok(e) = e else { continue };
                    let name = e.file_name().to_string_lossy().into_owned();
                    if name.starts_with('.') {
                        continue;
                    }
                    let md = e.metadata().ok();
                    v.push(DirEntry {
                        name,
                        dir: md.as_ref().is_some_and(|m| m.is_dir()),
                        size: md.map(|m| m.len()).unwrap_or(0),
                    });
                }
                v.sort_by(|a, b| b.dir.cmp(&a.dir).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
                Ok(v)
            })();
            send(Res::Dir { path, entries });
        }
        Req::Upgrade { printer, hints, force, trust } => {
            // (a worker of its own: it never holds up a job or a refresh, and has its own time budget)
            let ctx = ctx_for(store, &Trust::default(), None);
            let result = resolve(store, &printer).and_then(|s| {
                let opts = axross_printer_engine::upgrade::UpgradeOpts {
                    ports: ports.clone(),
                    hints,
                    force,
                    trust,
                    ..Default::default()
                };
                axross_printer_engine::upgrade::advise(&s, &ctx, &opts)
            });
            send(Res::Advice { printer, result });
        }
        Req::Switch { printer, target, trust } => {
            let ctx = ctx_for(store, &trust, None);
            let result = axross_printer_engine::upgrade::switch(&ctx, &printer, &target);
            send(Res::Switched { printer, target, result });
        }
        Req::UpgradeChoice { printer, choice } => {
            use axross_printer_engine::upgrade as up;
            let r = match &choice {
                UpgradeChoice::NotNow(t) => up::snooze(store, &printer, t),
                UpgradeChoice::Never => up::never(store, &printer),
                UpgradeChoice::NoProbe(on) => up::set_no_probe(store, &printer, *on),
                UpgradeChoice::Revert => up::revert(store, &printer).map(|_| ()),
            };
            if let Err(e) = r {
                send(Res::Done { what: t!("gui.done.choice_not_saved", printer = printer.as_str()), result: Err(e) });
            }
            // the list (and with it the printer's profile) is read again
            send(Res::Printers(store.load().map(|c| c.printers)));
            if let Ok(Some(saved)) = store.find(&printer) {
                let ctx = ctx_for(store, &Trust::default(), None);
                if let Ok(s) = resolve(store, &saved.name) {
                    let opts =
                        axross_printer_engine::upgrade::UpgradeOpts { ports: ports.clone(), ..Default::default() };
                    send(Res::Advice { printer, result: axross_printer_engine::upgrade::advise(&s, &ctx, &opts) });
                }
            }
        }
        Req::LoadSettings => {
            // a damaged file: say so loudly, and go on with what stays in force (never silently relaxed)
            let l = store.load_settings_safe();
            if let Some(w) = l.warning {
                send(Res::Settings(Err(Error::Local(w))));
            }
            send(Res::Settings(Ok(l.settings)));
        }
        Req::SaveSettings(s) => {
            let r = store.update_settings(|x| *x = s.clone()).map(|_| s);
            send(Res::Settings(r));
        }
        Req::History => send(Res::History(axross_printer_engine::history::load(store))),
        Req::TakeInterrupted => {
            let jobs = store.take_interrupted();
            for j in &jobs {
                axross_printer_engine::history::record(
                    store,
                    &Entry {
                        time: axross_printer_engine::history::now(),
                        printer: j.printer.clone(),
                        name: j.name.clone(),
                        pages: 0,
                        bytes: 0,
                        job_id: None,
                        result: "interrupted".into(),
                    },
                );
            }
            if !jobs.is_empty() {
                send(Res::History(axross_printer_engine::history::load(store)));
                send(Res::Interrupted(jobs));
            }
        }
        Req::ClearHistory => {
            axross_printer_engine::history::clear(store);
            send(Res::History(Vec::new()));
        }
    }
}

/// A connection to a saved printer failed: the next successful one looks for
/// other protocols again.
fn note_failure(store: &Store, printer: &str, e: Option<&Error>) {
    if matches!(e, Some(Error::Unreachable(_) | Error::Timeout(_))) {
        axross_printer_engine::upgrade::note_failure(store, printer);
    }
}
