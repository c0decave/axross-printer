//! The application state and its reaction to the worker's answers. What is
//! drawn is in `views.rs` and `dialogs.rs`; everything slow is in
//! `worker.rs`. The window thread only reads the latest snapshot.

use crate::worker::{DirEntry, PrintReq, Req, Res, Trust, Worker};
use axross_printer_core::caps::{Capabilities, JobInfo, PrinterState, PrinterStatus};
use axross_printer_core::error::{CertInfo, TrustError};
use axross_printer_core::store::SavedPrinter;
use axross_printer_core::{Error, JobOptions, Scheme};
use axross_printer_discover::Discovered;
use axross_printer_engine::history::Entry;
use axross_printer_engine::{Event, PrinterInfo};
use axross_printer_usb::UsbPrinter;
use std::time::{Duration, Instant};

pub struct PrinterRow {
    pub saved: SavedPrinter,
    pub info: Option<PrinterInfo>,
    pub status: Option<PrinterStatus>,
    /// The last failure, as text (the reason a printer shows as offline).
    pub error: Option<String>,
    pub loading: bool,
    pub polled: Option<Instant>,
    pub jobs: Vec<JobInfo>,
    /// What the last check for a better protocol found.
    pub advice: Option<axross_printer_engine::upgrade::Advice>,
    /// When the check was last asked for (at most every few minutes).
    pub upgrade_asked: Option<Instant>,
}

impl PrinterRow {
    pub fn new(saved: SavedPrinter) -> PrinterRow {
        PrinterRow {
            saved,
            info: None,
            status: None,
            error: None,
            loading: false,
            polled: None,
            jobs: Vec::new(),
            advice: None,
            upgrade_asked: None,
        }
    }

    pub fn scheme(&self) -> Scheme {
        self.saved.parsed_uri().map(|u| u.scheme).unwrap_or(Scheme::Socket)
    }

    pub fn caps(&self) -> Option<&Capabilities> {
        self.info.as_ref().map(|i| &i.caps)
    }

    pub fn state(&self) -> Option<PrinterState> {
        self.status.as_ref().map(|s| s.state).or_else(|| self.info.as_ref().map(|i| i.status.state))
    }

    pub fn status(&self) -> Option<&PrinterStatus> {
        self.status.as_ref().or_else(|| self.info.as_ref().map(|i| &i.status))
    }
}

/// What to send again after a certificate decision.
#[derive(Clone)]
pub enum Retry {
    Info(String),
    Probe {
        addr: String,
        allow_plain: bool,
    },
    Print(PrintReq),
    Jobs(String),
    Cancel {
        printer: String,
        id: u32,
    },
    Identify(String),
    /// Switch to a better protocol (its certificate is new).
    Switch {
        printer: String,
        target: String,
    },
}

/// The scanner found PostScript that runs code it cannot check: the user
/// decides for this one job.
pub struct DynamicDialog {
    pub req: PrintReq,
    pub reasons: Vec<String>,
    pub more: usize,
    /// The queue row this question is about (strict mode, batch).
    pub item: Option<u64>,
    /// Files of that batch still waiting (for "this and all remaining").
    pub batch_remaining: usize,
}

pub struct TrustDialog {
    pub cert: CertInfo,
    /// For a changed certificate: the pinned fingerprint.
    pub old: Option<String>,
    pub confirmed: bool,
    pub retry: Retry,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AddTab {
    Network,
    Address,
    Usb,
}

pub struct AddDialog {
    pub tab: AddTab,
    pub address: String,
    /// What was chosen or typed, and what it answered.
    pub candidate: Option<String>,
    pub probing: bool,
    pub probe: Option<Result<Box<(PrinterInfo, SavedPrinter)>, String>>,
    pub name: String,
    pub language: Option<axross_printer_core::Language>,
    pub paper: String,
    pub duplex: bool,
    pub color: bool,
    pub allow_plain: bool,
    pub plain_asked: bool,
    pub error: Option<String>,
}

pub struct PrintDialog {
    pub printer: String,
    pub path: String,
    pub opts: JobOptions,
    pub copies_text: String,
    pub pages_text: String,
    pub media: String,
    pub page: u32,
    pub total: u32,
    pub texture: Option<egui::TextureHandle>,
    pub preview_error: Option<String>,
    pub preview_busy: bool,
    pub plan: Option<Result<String, String>>,
    pub dirty_at: Option<Instant>,
    pub need_preview: bool,
    pub req_id: u64,
    pub job: Option<u64>,
    pub progress: Vec<String>,
    pub fraction: Option<f32>,
    pub error: Option<String>,
    pub done: Option<String>,
    pub browse: Option<Browse>,
    /// What the scanner found in the file that was sent (a warning, never a stop).
    pub scan_warnings: Vec<axross_printer_engine::ScanWarning>,
    pub warn_details: bool,
    /// "Send file as it is (no conversion)".
    pub as_is: bool,
    /// Several files: all of them (the first one is shown in the preview).
    pub batch: Option<Vec<String>>,
    /// Send a batch to an IPP printer all at once.
    pub parallel: bool,
    /// How the last job went out: as it is (true) or converted (false).
    pub went_as_is: Option<bool>,
}

pub struct Browse {
    pub dir: String,
    pub entries: Option<Result<Vec<DirEntry>, String>>,
}

pub struct App {
    pub w: Worker,
    pub dark: bool,
    pub store_dir: std::path::PathBuf,
    pub printers: Vec<PrinterRow>,
    pub selected: Option<String>,
    pub discovered: Vec<Discovered>,
    pub usb: Vec<UsbPrinter>,
    pub scanning: bool,
    pub scan_note: Option<String>,
    pub print: Option<PrintDialog>,
    pub add: Option<AddDialog>,
    pub trust: Option<TrustDialog>,
    /// "This file runs code that cannot be checked": waiting for the answer.
    pub dynamic: Option<DynamicDialog>,
    /// The About window is open.
    pub about: bool,
    /// Certificate questions that arrived while one was open: asked in turn,
    /// each with its own retry (a job is never left waiting for a question
    /// that was dropped).
    pub trust_queue: std::collections::VecDeque<TrustDialog>,
    pub toast: Option<(bool, String, Instant)>,
    /// A notice that stays until it is closed (a toast is gone after seconds, or when the next
    /// one comes): the print jobs the last run did not finish, files that were left out.
    pub lasting: Option<String>,
    pub history: Vec<Entry>,
    pub show_history: bool,
    pub confirm_remove: Option<String>,
    pub next_id: u64,
    pub started: Instant,
    pub poll_every: Duration,
    pub dropped: Option<String>,
    /// Files named on the command line, waiting for the list of printers: they open the print
    /// dialog as dropped files do.
    pub open_files: Vec<std::path::PathBuf>,
    pub settings: axross_printer_core::Settings,
    /// settings.toml was damaged: what stays in force instead, until the user saves again.
    pub settings_warning: Option<String>,
    pub show_settings: bool,
    pub files: crate::files::Files,
    pub tab: crate::files::Tab,
    pub queue: Vec<crate::queue::QItem>,
    pub batches: Vec<crate::queue::Batch>,
    pub dynamic_queue: std::collections::VecDeque<DynamicDialog>,
    /// Where the printers are on the screen this frame (for drops).
    pub printer_rects: Vec<(String, egui::Rect)>,
    /// The check for new releases and the self-update (the setting `update_mode`).
    pub updater: crate::updater::Updater,
    /// The question before quitting while print jobs are not finished.
    pub quit: crate::quit::QuitState,
}

fn media_name_ok(s: &str) -> bool {
    axross_printer_core::job::MediaSize::resolve(s).is_ok()
}

impl App {
    pub fn new(ctx: &egui::Context, w: Worker, store_dir: std::path::PathBuf) -> App {
        Self::with_fs(ctx, w, store_dir, std::sync::Arc::new(crate::fsops::RealFs))
    }

    /// The file browser reads folders through `fs` (tests plug in one that stalls).
    pub fn with_fs(
        ctx: &egui::Context,
        w: Worker,
        store_dir: std::path::PathBuf,
        fs: std::sync::Arc<dyn crate::fsops::Fs>,
    ) -> App {
        crate::theme::apply(ctx, true);
        let files = crate::files::Files::new(ctx, store_dir.clone(), fs);
        let app = App {
            w,
            dark: true,
            store_dir,
            printers: Vec::new(),
            selected: None,
            discovered: Vec::new(),
            usb: Vec::new(),
            scanning: false,
            scan_note: None,
            print: None,
            add: None,
            trust: None,
            dynamic: None,
            about: false,
            trust_queue: std::collections::VecDeque::new(),
            toast: None,
            lasting: None,
            history: Vec::new(),
            show_history: false,
            confirm_remove: None,
            next_id: 1,
            started: Instant::now(),
            poll_every: Duration::from_secs(20),
            dropped: None,
            open_files: Vec::new(),
            settings: Default::default(),
            settings_warning: None,
            show_settings: false,
            files,
            tab: crate::files::Tab::Printer,
            queue: Vec::new(),
            batches: Vec::new(),
            dynamic_queue: std::collections::VecDeque::new(),
            printer_rects: Vec::new(),
            updater: crate::updater::Updater::default(),
            quit: crate::quit::QuitState::default(),
        };
        app.send(Req::LoadSettings);
        app.send(Req::ListPrinters);
        app.send(Req::History);
        app.send(Req::TakeInterrupted);
        app
    }

    pub fn send(&self, r: Req) {
        let _ = self.w.tx.send(r);
    }

    pub fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// How new releases are looked for (the setting; a word that is none counts as off).
    pub fn update_mode(&self) -> axross_printer_update::UpdateMode {
        axross_printer_update::UpdateMode::from_key(&self.settings.update_mode)
            .unwrap_or(axross_printer_update::UpdateMode::Off)
    }

    pub fn say(&mut self, ok: bool, text: impl Into<String>) {
        self.toast = Some((ok, text.into(), Instant::now()));
    }

    /// Add to the notice that stays until it is closed.
    pub(crate) fn keep_notice(&mut self, text: String) {
        match self.lasting.as_mut() {
            Some(l) => {
                l.push(' ');
                l.push_str(&text);
            }
            None => self.lasting = Some(text),
        }
    }

    pub fn row(&self, name: &str) -> Option<&PrinterRow> {
        self.printers.iter().find(|p| p.saved.name == name)
    }

    pub fn row_mut(&mut self, name: &str) -> Option<&mut PrinterRow> {
        self.printers.iter_mut().find(|p| p.saved.name == name)
    }

    pub fn selected_row(&self) -> Option<&PrinterRow> {
        self.selected.as_deref().and_then(|n| self.row(n))
    }

    pub fn refresh(&mut self, name: &str) {
        if let Some(r) = self.row_mut(name) {
            if r.loading {
                return;
            }
            r.loading = true;
            r.polled = Some(Instant::now());
        }
        // (the job list follows the answer: two requests meeting an unknown
        // certificate would ask the same question twice)
        self.send(Req::Info { printer: name.to_string(), trust: Trust::default() });
    }

    /// After a successful connection: ask a worker whether the same printer
    /// speaks a better protocol (cached by the engine; at most every five
    /// minutes per printer here, at once after `forget`).
    pub fn check_upgrade(&mut self, name: &str, force: bool) {
        let hints = self.discovered.clone();
        let Some(r) = self.row_mut(name) else { return };
        if r.saved.no_probe || r.saved.upgrade_never {
            r.advice = None;
            return;
        }
        if !force && r.upgrade_asked.is_some_and(|t| t.elapsed() < Duration::from_secs(300)) {
            return;
        }
        r.upgrade_asked = Some(Instant::now());
        let name = name.to_string();
        self.send(Req::Upgrade { printer: name, hints, force, trust: None });
    }

    pub fn start_scan(&mut self) {
        if !self.scanning {
            self.scanning = true;
            self.scan_note = None;
            self.send(Req::Discover);
        }
    }

    /// A certificate question from any answer opens the dialog; everything
    /// else is shown as a message.
    pub(crate) fn failure(&mut self, e: Error, retry: Retry, what: &str) {
        let dialog = match e {
            Error::Trust(TrustError::Unknown(cert)) => TrustDialog { cert: *cert, old: None, confirmed: false, retry },
            Error::Trust(TrustError::Changed { old_sha256, new }) => {
                TrustDialog { cert: *new, old: Some(old_sha256), confirmed: false, retry }
            }
            Error::Cancelled => return,
            e => {
                self.say(false, format!("{what}: {e}"));
                return;
            }
        };
        if self.trust.is_none() {
            self.trust = Some(dialog);
            return;
        }
        // one question at a time: the others wait their turn. The same
        // question for the same kind of background refresh is not asked twice;
        // a job (or anything the user started) always gets its turn.
        let background = matches!(dialog.retry, Retry::Info(_) | Retry::Jobs(_));
        let same = |d: &TrustDialog| {
            d.cert.sha256 == dialog.cert.sha256
                && std::mem::discriminant(&d.retry) == std::mem::discriminant(&dialog.retry)
        };
        if background && (self.trust.as_ref().is_some_and(same) || self.trust_queue.iter().any(same)) {
            // the next refresh asks again if the answer was "no"
            self.release(&dialog.retry, t!("gui.trust.waiting"));
            return;
        }
        if self.trust_queue.len() >= 16 {
            self.release(&dialog.retry, t!("gui.trust.too_many"));
            return;
        }
        self.trust_queue.push_back(dialog);
    }

    /// A request that will not be retried: stop its spinner and say why and
    /// what to do next.
    fn release(&mut self, retry: &Retry, why: String) {
        match retry {
            Retry::Print(req) if self.queue.iter().any(|i| i.job == Some(req.job)) => {
                self.queue_released(req.job, &t!("gui.release.queue", why = why.as_str()));
            }
            Retry::Print(_) => {
                if let Some(p) = self.print.as_mut() {
                    p.job = None;
                    p.fraction = None;
                    p.error = Some(t!("gui.release.print", why = why.as_str()));
                }
            }
            Retry::Probe { .. } => {
                if let Some(a) = self.add.as_mut() {
                    a.probing = false;
                    a.error = Some(t!("gui.release.check", why = why.as_str()));
                }
            }
            Retry::Info(n) => {
                if let Some(r) = self.row_mut(n) {
                    r.loading = false;
                    r.error = Some(why.clone());
                }
            }
            Retry::Jobs(_) => {}
            Retry::Cancel { .. } | Retry::Identify(_) | Retry::Switch { .. } => self.say(false, why),
        }
    }

    pub fn trust_decided(&mut self, accept: bool) {
        let Some(d) = self.trust.take() else { return };
        // Questions about the same certificate of the same printer are
        // answered by this decision too: never ask the same thing twice (a
        // second "replace the pin" would show a stale old fingerprint).
        let (same, rest): (Vec<TrustDialog>, Vec<TrustDialog>) = std::mem::take(&mut self.trust_queue)
            .into_iter()
            .partition(|q| q.cert.sha256 == d.cert.sha256 && q.cert.host == d.cert.host);
        self.trust_queue = rest.into();
        self.trust = self.trust_queue.pop_front();
        for q in std::iter::once(d).chain(same) {
            if !accept {
                self.release(&q.retry, t!("gui.trust.not_trusted"));
                continue;
            }
            let trust = Trust { fingerprint: Some(q.cert.sha256.clone()), replace: q.old.is_some() };
            match q.retry {
                Retry::Info(p) => self.send(Req::Info { printer: p, trust }),
                Retry::Probe { addr, allow_plain } => self.send(Req::Probe { addr, allow_plain, trust }),
                Retry::Print(req) => self.send(Req::Print { req, trust }),
                Retry::Jobs(p) => self.send(Req::Jobs { printer: p, trust }),
                Retry::Cancel { printer, id } => self.send(Req::CancelPrinterJob { printer, id, trust }),
                Retry::Identify(p) => self.send(Req::Identify { printer: p, trust }),
                Retry::Switch { printer, target } => self.send(Req::Switch { printer, target, trust }),
            }
        }
    }

    /// Take what the worker has answered (never blocks).
    pub fn poll(&mut self, ctx: &egui::Context) {
        while let Ok(r) = self.w.rx.try_recv() {
            self.apply(r, ctx);
        }
        // light polling of every printer's status, staggered, one at a time
        let now = Instant::now();
        if now.duration_since(self.started) > Duration::from_millis(400) {
            let due: Option<String> = self
                .printers
                .iter()
                .filter(|p| !p.loading && p.polled.is_none_or(|t| now.duration_since(t) > self.poll_every))
                .map(|p| p.saved.name.clone())
                .next();
            if let Some(n) = due {
                if self.selected.as_deref() == Some(n.as_str()) || self.row(&n).is_some_and(|r| r.info.is_none()) {
                    self.refresh(&n);
                } else if let Some(r) = self.row_mut(&n) {
                    r.polled = Some(now);
                    self.send(Req::Status { printer: n });
                }
            }
        }
        self.queue_tick();
        self.files_poll(ctx);
        // the checks for new releases (on threads of their own; the setting Off asks nothing), what they found
        let mode = self.update_mode();
        self.updater.background(ctx, mode);
        if let Some(notice) = self.updater.take_notice() {
            self.say(true, notice);
        }
        // debounce of the print dialog
        if let Some(p) = self.print.as_mut()
            && p.dirty_at.is_some_and(|t| now.duration_since(t) > Duration::from_millis(250))
            && p.job.is_none()
        {
            p.dirty_at = None;
            self.refresh_print_dialog();
        }
        if let Some((_, _, t)) = &self.toast
            && now.duration_since(*t) > Duration::from_secs(8)
        {
            self.toast = None;
        }
        ctx.request_repaint_after(Duration::from_millis(500));
    }

    fn apply(&mut self, r: Res, ctx: &egui::Context) {
        match r {
            Res::Printers(Ok(list)) => {
                let old: Vec<PrinterRow> = std::mem::take(&mut self.printers);
                self.printers = list
                    .into_iter()
                    .map(|s| match old.iter().position(|o| o.saved.name == s.name) {
                        Some(_) => {
                            let mut o = old
                                .iter()
                                .find(|o| o.saved.name == s.name)
                                .map(|o| PrinterRow {
                                    saved: s.clone(),
                                    info: o.info.clone(),
                                    status: o.status.clone(),
                                    error: o.error.clone(),
                                    loading: o.loading,
                                    polled: o.polled,
                                    jobs: o.jobs.clone(),
                                    advice: o.advice.clone(),
                                    upgrade_asked: o.upgrade_asked,
                                })
                                .expect("row");
                            o.saved = s;
                            o
                        }
                        None => PrinterRow::new(s),
                    })
                    .collect();
                if self.selected.as_ref().is_none_or(|n| self.row(n).is_none()) {
                    self.selected = self.printers.first().map(|p| p.saved.name.clone());
                }
                if let Some(n) = self.selected.clone()
                    && self.row(&n).is_some_and(|r| r.info.is_none() && !r.loading)
                {
                    self.refresh(&n);
                }
                // (a printer that answered before and was just changed: "look for better protocols" turned on)
                for n in
                    self.printers.iter().filter(|r| r.info.is_some()).map(|r| r.saved.name.clone()).collect::<Vec<_>>()
                {
                    self.check_upgrade(&n, false);
                }
                self.open_the_files_given();
            }
            Res::Printers(Err(e)) => self.say(false, t!("gui.err.printer_list", error = e.to_string())),
            Res::Info { printer, result } => match result {
                Ok(info) => {
                    if let Some(r) = self.row_mut(&printer) {
                        r.loading = false;
                        r.error = None;
                        r.status = Some(info.status.clone());
                        r.info = Some(*info);
                    }
                    self.check_upgrade(&printer, false);
                    if self.row(&printer).is_some_and(|r| matches!(r.scheme(), Scheme::Ipp | Scheme::Ipps)) {
                        self.send(Req::Jobs { printer, trust: Trust::default() });
                    }
                }
                Err(e) => {
                    if let Some(r) = self.row_mut(&printer) {
                        r.loading = false;
                        r.status = None;
                        r.upgrade_asked = None;
                        r.error = Some(axross_printer_core::text::sanitize(&e.to_string(), 200));
                    }
                    // (background checks of an unreachable printer are not news: the list shows it)
                    if matches!(e, Error::Trust(_)) {
                        self.failure(e, Retry::Info(printer), &t!("gui.what.printer"));
                    }
                }
            },
            Res::Status { printer, result } => {
                if let Some(r) = self.row_mut(&printer) {
                    match result {
                        Ok(s) => {
                            r.status = Some(s);
                            r.error = None;
                        }
                        Err(e) => {
                            r.status = None;
                            r.error = Some(axross_printer_core::text::sanitize(&e.to_string(), 200));
                        }
                    }
                }
            }
            Res::Discovered(l) => self.discovered = l,
            Res::DiscoverDone(note) => {
                self.scanning = false;
                self.scan_note = note;
            }
            Res::Usb(l) => self.usb = l,
            Res::Probed { addr, result } => {
                let Some(a) = self.add.as_mut() else { return };
                if a.candidate.as_deref() != Some(addr.as_str()) {
                    return;
                }
                a.probing = false;
                match result {
                    Ok(b) => {
                        a.error = None;
                        if a.name.is_empty() {
                            let model = &b.0.caps.make_model;
                            a.name = suggest_name(if model.is_empty() { &addr } else { model });
                        }
                        a.language = b.1.language.or_else(|| {
                            let probed: Vec<_> = b.0.languages.iter().map(|(l, _)| *l).collect();
                            use axross_printer_core::Language as L;
                            [L::Pclxl, L::PostScript, L::Pcl, L::Pdf, L::Pwg, L::Urf]
                                .into_iter()
                                .find(|l| probed.contains(l))
                        });
                        a.probe = Some(Ok(b));
                    }
                    Err(e) => {
                        a.probe = Some(Err(e.to_string()));
                        let allow = a.allow_plain;
                        self.failure(e, Retry::Probe { addr, allow_plain: allow }, &t!("gui.what.probe"));
                    }
                }
            }
            Res::Saved(Ok(name)) => {
                self.add = None;
                // (a printer just added answered a moment ago: look for a better protocol of it once the list is read)
                if let Some(r) = self.row_mut(&name) {
                    r.upgrade_asked = None;
                }
                self.selected = Some(name.clone());
                self.send(Req::ListPrinters);
                self.say(true, t!("gui.msg.saved", name = name.as_str()));
            }
            Res::Saved(Err(e)) => {
                if let Some(a) = self.add.as_mut() {
                    a.error = Some(e.to_string());
                }
            }
            Res::Removed(n) => {
                if self.selected.as_deref() == Some(n.as_str()) {
                    self.selected = None;
                }
                self.send(Req::ListPrinters);
                self.say(true, t!("gui.msg.removed", name = n.as_str()));
            }
            Res::Event { job, ev } => {
                if self.queue_event(job, &ev) {
                    return;
                }
                if let Some(p) = self.print.as_mut().filter(|p| p.job == Some(job)) {
                    match ev {
                        Event::Info(m) => p.progress.push(m),
                        Event::Mode { as_is } => p.went_as_is = Some(as_is),
                        Event::ScanWarning(w) => {
                            if !p.scan_warnings.contains(&w) {
                                p.scan_warnings.push(w);
                            }
                        }
                        Event::Rendering { done, total } => {
                            p.fraction = Some(done as f32 / total.max(1) as f32 * 0.6);
                            let head = t!("gui.progress.rendering_head");
                            p.progress.retain(|l| !l.starts_with(&head));
                            p.progress.push(t!("gui.progress.rendering", done = done, total = total));
                        }
                        Event::Sending { sent, total } => {
                            p.fraction = Some(0.6 + sent as f32 / total.max(1) as f32 * 0.4);
                            let head = t!("gui.progress.sending_head");
                            p.progress.retain(|l| !l.starts_with(&head));
                            p.progress.push(t!(
                                "gui.progress.sending",
                                sent = axross_printer_core::text::human_bytes(sent),
                                total = axross_printer_core::text::human_bytes(total)
                            ));
                        }
                        Event::Sent { job_id } => p.progress.push(match job_id {
                            Some(id) => t!("gui.progress.accepted", id = id),
                            None => t!("gui.progress.sent"),
                        }),
                        Event::State(s) => p.progress.push(t!("gui.progress.job_state", state = s.label())),
                    }
                }
            }
            Res::JobDone { job, printer, result } => {
                if self.queue_done(job, &printer, &result) {
                    // (a certificate question for a queue row is asked, then the job is sent again)
                    if let Err(e @ Error::Trust(_)) = result
                        && let Some(it) = self.queue.iter().find(|i| i.job == Some(job))
                    {
                        let req = PrintReq {
                            job,
                            printer: printer.clone(),
                            path: it.path.clone(),
                            opts: it.opts.clone(),
                            allow_dynamic_ps: self.batches.iter().any(|b| b.id == it.batch && b.allow_dynamic),
                        };
                        self.failure(e, Retry::Print(req), &t!("gui.what.print"));
                    }
                    return;
                }
                self.send(Req::History);
                let mine = self.print.as_ref().is_some_and(|p| p.job == Some(job));
                match result {
                    Ok(r) => {
                        if let Some(p) = self.print.as_mut().filter(|_| mine) {
                            p.job = None;
                            p.fraction = Some(1.0);
                            p.done = Some(match r.job_id {
                                Some(id) => t!("gui.done.sent_job", printer = printer.as_str(), id = id),
                                None => t!("gui.done.sent", printer = printer.as_str()),
                            });
                        }
                        self.refresh(&printer);
                    }
                    Err(Error::Refused(r)) => {
                        if mine {
                            self.refused(job, &printer, r);
                        }
                    }
                    Err(e) => {
                        if mine {
                            if let Some(p) = self.print.as_mut() {
                                p.job = None;
                                p.fraction = None;
                                if !matches!(e, Error::Trust(_)) {
                                    p.error = Some(e.to_string());
                                }
                            }
                            if let Some(req) = self.print.as_ref().map(|p| PrintReq {
                                job,
                                printer: printer.clone(),
                                path: p.path.clone(),
                                opts: p.opts.clone(),
                                allow_dynamic_ps: false,
                            }) {
                                if matches!(e, Error::Trust(_))
                                    && let Some(p) = self.print.as_mut()
                                {
                                    p.job = Some(job);
                                }
                                self.failure(e, Retry::Print(req), &t!("gui.what.print"));
                            }
                        }
                    }
                }
            }
            Res::Preview { id, result } => {
                if let Some(p) = self.print.as_mut().filter(|p| p.req_id == id) {
                    p.preview_busy = false;
                    match result {
                        Ok((page, total)) => {
                            p.total = total;
                            p.preview_error = None;
                            let img =
                                egui::ColorImage::from_rgb([page.width as usize, page.height as usize], &page.data);
                            p.texture = Some(ctx.load_texture("preview", img, egui::TextureOptions::LINEAR));
                        }
                        Err(e) => {
                            p.preview_error = Some(e.to_string());
                            p.texture = None;
                        }
                    }
                }
            }
            Res::Plan { id, result } => {
                if let Some(p) = self.print.as_mut().filter(|p| p.req_id == id) {
                    p.plan = Some(result.map_err(|e| e.to_string()));
                }
            }
            Res::Jobs { printer, result } => match result {
                Ok(j) => {
                    if let Some(r) = self.row_mut(&printer) {
                        r.jobs = j;
                    }
                }
                Err(Error::Unsupported(_)) => {}
                Err(e) => self.failure(e, Retry::Jobs(printer), &t!("gui.what.job_list")),
            },
            Res::Done { what, result } => match result {
                Ok(()) => {
                    self.say(true, t!("gui.msg.done", what = what.as_str()));
                    if let Some(n) = self.selected.clone() {
                        self.send(Req::Jobs { printer: n, trust: Trust::default() });
                    }
                }
                Err(e) => self.say(false, format!("{what}: {e}")),
            },
            Res::Dir { path, entries } => {
                if let Some(b) = self.print.as_mut().and_then(|p| p.browse.as_mut()).filter(|b| b.dir == path) {
                    b.entries = Some(entries);
                }
            }
            Res::History(h) => self.history = h,
            Res::Interrupted(jobs) => self.say_interrupted(&jobs),
            Res::Settings(Ok(s)) => self.settings = s,
            Res::Advice { printer, result } => match result {
                Ok(adv) => {
                    // the setting on: take an IPPS suggestion (a new certificate still asks the user, through the trust dialog)
                    let auto = self.settings.auto_upgrade_ipps
                        && adv.suggestion.as_ref().is_some_and(|s| s.scheme == Scheme::Ipps);
                    let target = adv.suggestion.as_ref().map(|s| s.target.clone());
                    if let Some(r) = self.row_mut(&printer) {
                        r.advice = Some(adv);
                    }
                    if auto && let Some(target) = target {
                        self.send(Req::Switch { printer, target, trust: Trust::default() });
                    }
                }
                Err(e) => log::debug!("the check for other protocols of {printer}: {e}"),
            },
            Res::Switched { printer, target, result } => match result {
                Ok(new) => {
                    let uri = new.uri.clone();
                    if let Some(r) = self.row_mut(&printer) {
                        r.saved = new;
                        r.advice = None;
                        r.info = None;
                        r.status = None;
                        r.upgrade_asked = Some(Instant::now());
                    }
                    self.say(true, t!("gui.msg.switched", printer = printer.as_str(), uri = uri.as_str()));
                    self.send(Req::ListPrinters);
                    self.refresh(&printer);
                }
                // (the target comes with the answer, not from the row's advice: another check may have
                // ended in between and replaced that, and the question would never be asked)
                Err(e @ Error::Trust(_)) => {
                    self.failure(e, Retry::Switch { printer, target }, &t!("gui.what.switch"));
                }
                Err(e) => {
                    self.say(false, t!("gui.err.switch_failed", printer = printer.as_str(), error = e.to_string()))
                }
            },
            Res::Settings(Err(e)) => {
                let t = e.to_string();
                if t.contains("is damaged") {
                    // loud and lasting (a toast alone would be gone in seconds)
                    self.settings_warning = Some(t.clone());
                }
                self.say(false, t!("gui.err.settings", text = t.as_str()));
            }
        }
    }

    // ------------------------------------------------------------ dialogs

    /// The files of the command line, once there is a printer to show them for: one opens the print
    /// dialog, several a batch. Nothing is sent before the user's click.
    fn open_the_files_given(&mut self) {
        if self.open_files.is_empty() {
            return;
        }
        if self.printers.is_empty() {
            // (kept: the dialog opens once a printer is added)
            self.say(false, t!("gui.queue.add_first"));
            return;
        }
        let files = std::mem::take(&mut self.open_files);
        self.drop_paths(files, None);
    }

    pub fn open_print(&mut self, path: Option<String>) {
        let printer = self.selected.clone().or_else(|| self.printers.first().map(|p| p.saved.name.clone()));
        let Some(printer) = printer else {
            self.say(false, t!("gui.msg.add_first"));
            return;
        };
        let id = self.id();
        let dir = std::env::current_dir().map(|d| d.to_string_lossy().into_owned()).unwrap_or_else(|_| ".".into());
        let have = path.is_some();
        self.print = Some(PrintDialog {
            printer,
            path: path.unwrap_or_default(),
            opts: JobOptions::default(),
            copies_text: "1".into(),
            pages_text: String::new(),
            media: String::new(),
            page: 0,
            total: 0,
            texture: None,
            preview_error: None,
            preview_busy: false,
            plan: None,
            dirty_at: have.then(Instant::now),
            need_preview: true,
            req_id: id,
            job: None,
            progress: Vec::new(),
            fraction: None,
            error: None,
            done: None,
            browse: None,
            scan_warnings: Vec::new(),
            warn_details: false,
            as_is: false,
            batch: None,
            parallel: self.files.send_all_at_once,
            went_as_is: None,
        });
        let _ = dir;
    }

    /// The options of the dialog's fields (texts parsed), or what is wrong.
    pub fn print_options(p: &PrintDialog) -> Result<JobOptions, String> {
        let mut o = p.opts.clone();
        o.copies = p.copies_text.trim().parse::<u32>().map_err(|_| t!("gui.err.copies_number"))?;
        o.ranges = if p.pages_text.trim().is_empty() {
            Default::default()
        } else {
            axross_printer_core::PageRanges::parse(&p.pages_text).map_err(|e| e.to_string())?
        };
        o.media = (!p.media.is_empty() && media_name_ok(&p.media)).then(|| p.media.clone());
        o.as_is = p.as_is;
        o.validate().map_err(|e| e.to_string())?;
        Ok(o)
    }

    pub fn refresh_print_dialog(&mut self) {
        let Some(p) = self.print.as_ref() else { return };
        if p.path.trim().is_empty() {
            return;
        }
        let id_now = p.req_id;
        let (path, printer, page, need) = (p.path.clone(), p.printer.clone(), p.page, p.need_preview);
        let opts = Self::print_options(p);
        let caps = self.row(&printer).and_then(|r| r.caps().cloned()).map(Box::new);
        let opts = match opts {
            Ok(o) => o,
            Err(e) => {
                if let Some(p) = self.print.as_mut() {
                    p.plan = Some(Err(e));
                }
                return;
            }
        };
        let new_id = self.id();
        if let Some(p) = self.print.as_mut() {
            p.req_id = new_id;
            p.plan = None;
            p.preview_busy = need;
            p.need_preview = false;
        }
        let _ = id_now;
        self.send(Req::Plan {
            id: new_id,
            path: path.clone(),
            printer: printer.clone(),
            caps: caps.clone(),
            opts: Box::new(opts.clone()),
        });
        if need {
            self.send(Req::Preview { id: new_id, path, printer: Some(printer), caps, opts: Box::new(opts), page });
        }
    }

    pub fn start_print(&mut self) {
        if self.print.as_ref().is_some_and(|p| p.batch.is_some()) {
            return self.start_batch();
        }
        let Some(p) = self.print.as_ref() else { return };
        let opts = match Self::print_options(p) {
            Ok(o) => o,
            Err(e) => {
                if let Some(p) = self.print.as_mut() {
                    p.error = Some(e);
                }
                return;
            }
        };
        let (printer, path) = (p.printer.clone(), p.path.clone());
        let job = self.id();
        if let Some(p) = self.print.as_mut() {
            p.job = Some(job);
            p.error = None;
            p.done = None;
            p.progress.clear();
            p.scan_warnings.clear();
            p.fraction = Some(0.0);
        }
        self.send(Req::Print {
            req: PrintReq { job, printer, path, opts, allow_dynamic_ps: false },
            trust: Trust::default(),
        });
    }

    /// The passthrough scanner stopped the file. Code that cannot be checked
    /// is the user's decision (a dialog with the reasons); named printer
    /// control is never sent from the GUI.
    pub(crate) fn refused(&mut self, job: u64, printer: &str, r: axross_printer_core::error::Refusal) {
        use axross_printer_core::error::RefusalKind;
        let Some(p) = self.print.as_mut() else { return };
        p.job = None;
        p.fraction = None;
        let shown = r.reasons.iter().take(3).cloned().collect::<Vec<_>>().join("; ");
        match r.kind {
            RefusalKind::Control => {
                p.error = Some(t!("gui.refused.control", shown = shown.as_str()));
            }
            RefusalKind::DynamicCode => {
                p.error = None;
                let req = PrintReq {
                    job,
                    printer: printer.to_string(),
                    path: p.path.clone(),
                    opts: p.opts.clone(),
                    allow_dynamic_ps: true,
                };
                self.dynamic =
                    Some(DynamicDialog { req, reasons: r.reasons, more: r.more, item: None, batch_remaining: 0 });
            }
        }
    }

    /// The answer of the "code that cannot be checked" dialog.
    pub fn dynamic_decided(&mut self, allow: bool) {
        if self.dynamic.as_ref().is_some_and(|d| d.item.is_some()) {
            return self.queue_dynamic_decided(allow, false);
        }
        let Some(d) = self.dynamic.take() else { return };
        if !allow {
            if let Some(p) = self.print.as_mut() {
                p.error = Some(t!("gui.refused.declined"));
            }
            return;
        }
        let job = self.id();
        let mut req = d.req;
        req.job = job;
        if let Some(p) = self.print.as_mut() {
            p.job = Some(job);
            p.error = None;
            p.done = None;
            p.progress.clear();
            p.scan_warnings.clear();
            p.fraction = Some(0.0);
        }
        self.send(Req::Print { req, trust: Trust::default() });
    }

    pub fn open_add(&mut self, address: Option<String>) {
        let mut a = AddDialog {
            tab: if address.is_some() { AddTab::Address } else { AddTab::Network },
            address: address.clone().unwrap_or_default(),
            candidate: None,
            probing: false,
            probe: None,
            name: String::new(),
            language: None,
            paper: String::new(),
            duplex: false,
            color: true,
            allow_plain: false,
            plain_asked: false,
            error: None,
        };
        if let Some(addr) = address {
            a.candidate = Some(addr);
        }
        self.add = Some(a);
        if self.discovered.is_empty() && !self.scanning {
            self.start_scan();
        }
    }

    /// Ask an address what it is (add flow).
    pub fn probe(&mut self, addr: String) {
        let Some(a) = self.add.as_mut() else { return };
        a.candidate = Some(addr.clone());
        a.probing = true;
        a.probe = None;
        a.error = None;
        let is_plain = axross_printer_core::PrinterUri::parse(&addr).map(|u| u.scheme == Scheme::Ipp).unwrap_or(false);
        if is_plain && !a.allow_plain {
            // the warning comes first: nothing is sent unencrypted before it is accepted
            a.probing = false;
            a.plain_asked = true;
            return;
        }
        let allow = a.allow_plain;
        self.send(Req::Probe { addr, allow_plain: allow, trust: Trust::default() });
    }

    pub fn save_added(&mut self) {
        let Some(a) = self.add.as_mut() else { return };
        let Some(Ok(b)) = a.probe.as_ref() else {
            a.error = Some(t!("gui.add.check_first"));
            return;
        };
        let mut s = b.1.clone();
        s.name = a.name.trim().to_string();
        if let Err(e) = axross_printer_core::store::valid_name(&s.name) {
            a.error = Some(e.to_string());
            return;
        }
        let ipp = matches!(s.parsed_uri().map(|u| u.scheme), Ok(Scheme::Ipp | Scheme::Ipps));
        if !ipp {
            let Some(l) = a.language else {
                a.error = Some(t!("gui.add.choose_language"));
                return;
            };
            s.language = Some(l);
            s.pjl = matches!(l, axross_printer_core::Language::Pclxl | axross_printer_core::Language::Pcl)
                || b.0.languages.iter().any(|(_, src)| *src == "pjl");
        }
        s.allow_plain_ipp = a.allow_plain && s.parsed_uri().map(|u| u.scheme == Scheme::Ipp).unwrap_or(false);
        s.duplex = a.duplex;
        s.color = a.color;
        s.paper = (!a.paper.trim().is_empty()).then(|| a.paper.trim().to_string());
        let s = s;
        self.send(Req::Save(Box::new(s)));
    }
}

fn suggest_name(s: &str) -> String {
    let n: String =
        s.chars().map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ' ') { c } else { '-' }).collect();
    n.trim().chars().take(40).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(suggest_name("HP LaserJet/200 (x)"), "HP LaserJet-200 -x-");
        assert!(axross_printer_core::store::valid_name(&suggest_name("a:b")).is_ok());
    }
}
