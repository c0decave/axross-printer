//! Printing several files: the batch queue, and how files get to it (the
//! browser's Print, a drop from the file manager, a drag from the browser
//! onto a printer, a dropped folder). One job per file, each with its own
//! state; one failing never stops the others; sequential by default.

use crate::app::{App, DynamicDialog};
use crate::browser::BReq;
use crate::files::DropDialog;
use crate::worker::{PrintReq, Req, Trust};
use axross_printer_core::error::{Refusal, RefusalKind};
use axross_printer_core::{Error, JobOptions, Scheme};
use axross_printer_engine::{Event, JobResult, ScanWarning};
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ItemState {
    Waiting,
    /// Reading, scanning, converting.
    Scanning,
    Sending,
    /// Waiting for the answer about code that cannot be checked (strict mode).
    Asking,
    Done,
    Failed,
    Cancelled,
}

impl ItemState {
    pub fn word(self) -> String {
        match self {
            ItemState::Waiting => t!("gui.queue.s_waiting"),
            ItemState::Scanning => t!("gui.queue.s_scanning"),
            ItemState::Sending => t!("gui.queue.s_sending"),
            ItemState::Asking => t!("gui.queue.s_asking"),
            ItemState::Done => t!("gui.queue.s_done"),
            ItemState::Failed => t!("gui.queue.s_failed"),
            ItemState::Cancelled => t!("gui.queue.s_cancelled"),
        }
    }

    pub fn active(self) -> bool {
        matches!(self, ItemState::Scanning | ItemState::Sending | ItemState::Asking)
    }

    pub fn finished(self) -> bool {
        matches!(self, ItemState::Done | ItemState::Failed | ItemState::Cancelled)
    }
}

pub struct QItem {
    pub id: u64,
    pub batch: u64,
    pub path: String,
    pub name: String,
    pub printer: String,
    pub opts: JobOptions,
    pub state: ItemState,
    pub fraction: f32,
    pub job: Option<u64>,
    /// The result, or why it failed.
    pub note: String,
    pub warnings: Vec<ScanWarning>,
    pub details: bool,
    /// `Some(true)`: went out as it is, `Some(false)`: converted here.
    pub as_is: Option<bool>,
}

pub struct Batch {
    pub id: u64,
    pub parallel: bool,
    /// Strict mode: the user agreed to dynamic code for the rest of this batch.
    pub allow_dynamic: bool,
}

impl App {
    fn queue_item_by_job(&mut self, job: u64) -> Option<&mut QItem> {
        self.queue.iter_mut().find(|i| i.job == Some(job))
    }

    fn pick_printer(&self, printer: Option<String>) -> Option<String> {
        printer
            .filter(|p| self.row(p).is_some())
            .or_else(|| self.selected.clone())
            .or_else(|| self.printers.first().map(|p| p.saved.name.clone()))
    }

    /// Print files (not folders) on a printer: one file opens the print
    /// dialog, several open it as a batch.
    pub fn print_paths(&mut self, paths: Vec<PathBuf>, printer: Option<String>) {
        let Some(printer) = self.pick_printer(printer) else {
            self.say(false, t!("gui.queue.add_first"));
            return;
        };
        // (the dialog, the queue and the engine take the name as text: one that is not UTF-8 would
        // be looked for under another name - it is left out and said)
        let (mut files, mut unreadable) = (Vec::new(), Vec::new());
        for p in paths {
            match p.into_os_string().into_string() {
                Ok(s) => files.push(s),
                Err(s) => unreadable.push(std::path::PathBuf::from(s)),
            }
        }
        if let Some(first) = unreadable.first() {
            let name = first.file_name().unwrap_or(first.as_os_str()).to_string_lossy().into_owned();
            self.keep_notice(t!("gui.queue.not_utf8", count = unreadable.len(), name = name.as_str()));
            if files.is_empty() {
                return;
            }
        }
        self.selected = Some(printer.clone());
        match files.len() {
            0 => self.say(false, t!("gui.queue.nothing")),
            1 => {
                self.open_print(Some(files[0].clone()));
                if let Some(p) = self.print.as_mut() {
                    p.printer = printer;
                }
            }
            _ => {
                self.open_print(Some(files[0].clone()));
                if let Some(p) = self.print.as_mut() {
                    p.printer = printer;
                    p.batch = Some(files);
                }
            }
        }
    }

    /// Files and folders dropped on the window or a printer: folders are
    /// looked at on the worker (how many printable files they hold) first.
    pub fn drop_paths(&mut self, paths: Vec<PathBuf>, printer: Option<String>) {
        if paths.is_empty() {
            return;
        }
        let Some(printer) = self.pick_printer(printer) else {
            self.say(false, t!("gui.queue.add_first"));
            return;
        };
        let id = self.id();
        self.files.start();
        self.files.send(BReq::Classify { id, paths, recursive: false, printer });
    }

    /// The worker's answer about a drop.
    pub(crate) fn classified(
        &mut self,
        printer: String,
        files: Vec<PathBuf>,
        dirs: Vec<crate::fsops::DirFiles>,
        errors: Vec<(PathBuf, String)>,
        recursive: bool,
    ) {
        // the same question again with "subfolders" ticked
        if let Some(d) = self.files.drop.as_mut().filter(|d| d.busy) {
            d.include = dirs.iter().map(|x| !x.files.is_empty()).collect();
            d.dirs = dirs;
            d.recursive = recursive;
            d.busy = false;
            return;
        }
        if dirs.is_empty() {
            self.finish_drop(printer, files, Vec::new(), errors);
            return;
        }
        let include = dirs.iter().map(|d| !d.files.is_empty()).collect();
        self.files.drop = Some(DropDialog { printer, files, dirs, include, recursive, errors, busy: false });
    }

    /// The answer of the folder question (or a drop without folders).
    pub fn finish_drop(
        &mut self,
        printer: String,
        files: Vec<PathBuf>,
        from_dirs: Vec<PathBuf>,
        errors: Vec<(PathBuf, String)>,
    ) {
        if !errors.is_empty() {
            let first =
                errors.iter().take(2).map(|(p, e)| format!("{}: {e}", p.display())).collect::<Vec<_>>().join("; ");
            self.say(false, t!("gui.queue.skipped", count = errors.len(), first = first.as_str()));
        }
        let mut all = files;
        all.extend(from_dirs);
        if all.is_empty() {
            if errors.is_empty() {
                self.say(false, t!("gui.queue.nothing_there"));
            }
            return;
        }
        self.print_paths(all, Some(printer));
    }

    /// The batch dialog's Print: one queue row per file.
    pub fn start_batch(&mut self) {
        let Some(p) = self.print.as_ref() else { return };
        let Some(files) = p.batch.clone() else { return };
        let opts = match Self::print_options(p) {
            Ok(o) => o,
            Err(e) => {
                if let Some(p) = self.print.as_mut() {
                    p.error = Some(e);
                }
                return;
            }
        };
        let printer = p.printer.clone();
        let want_parallel = p.parallel;
        // all at once only where the protocol has a connection per job
        let ipp = self.row(&printer).is_some_and(|r| matches!(r.scheme(), Scheme::Ipp | Scheme::Ipps));
        let batch = self.id();
        self.batches.push(Batch { id: batch, parallel: want_parallel && ipp, allow_dynamic: false });
        for f in files {
            let id = self.id();
            let name = std::path::Path::new(&f)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| f.clone());
            self.queue.push(QItem {
                id,
                batch,
                path: f,
                name,
                printer: printer.clone(),
                opts: opts.clone(),
                state: ItemState::Waiting,
                fraction: 0.0,
                job: None,
                note: String::new(),
                warnings: Vec::new(),
                details: false,
                as_is: None,
            });
        }
        if self.files.send_all_at_once != want_parallel {
            self.files.send_all_at_once = want_parallel;
            self.files.save_settings_now();
        }
        self.print = None;
    }

    /// Start what may start: one at a time per batch, or all of a parallel one.
    pub fn queue_tick(&mut self) {
        let batches: Vec<(u64, bool, bool)> =
            self.batches.iter().map(|b| (b.id, b.parallel, b.allow_dynamic)).collect();
        // each running job holds its file (up to 512 MiB) and a connection of the printer
        let cap = self.settings.parallel_cap();
        for (bid, parallel, allow_dynamic) in batches {
            loop {
                let running = self.queue.iter().filter(|i| i.batch == bid && i.state.active()).count();
                if (running > 0 && !parallel) || (parallel && running >= cap) {
                    break;
                }
                let Some(idx) = self.queue.iter().position(|i| i.batch == bid && i.state == ItemState::Waiting) else {
                    break;
                };
                let job = self.id();
                let it = &mut self.queue[idx];
                it.state = ItemState::Scanning;
                it.job = Some(job);
                let req = PrintReq {
                    job,
                    printer: it.printer.clone(),
                    path: it.path.clone(),
                    opts: it.opts.clone(),
                    allow_dynamic_ps: allow_dynamic,
                };
                self.send(Req::Print { req, trust: Trust::default() });
                if !parallel {
                    break;
                }
            }
        }
        // a batch with nothing left to do goes
        let live: Vec<u64> = self.queue.iter().map(|i| i.batch).collect();
        self.batches.retain(|b| live.contains(&b.id));
    }

    pub fn queue_cancel(&mut self, id: u64) {
        let mut job = None;
        if let Some(it) = self.queue.iter_mut().find(|i| i.id == id) {
            match it.state {
                ItemState::Waiting => it.state = ItemState::Cancelled,
                ItemState::Scanning | ItemState::Sending => job = it.job,
                ItemState::Asking => {
                    it.state = ItemState::Cancelled;
                    it.note = t!("gui.queue.not_sent");
                }
                _ => {}
            }
        }
        if let Some(j) = job {
            self.send(Req::CancelJob(j));
        }
        self.dynamic_queue.retain(|d| d.item != Some(id));
        if self.dynamic.as_ref().is_some_and(|d| d.item == Some(id)) {
            self.dynamic = self.dynamic_queue.pop_front();
        }
    }

    pub fn queue_cancel_all(&mut self) {
        let ids: Vec<u64> = self.queue.iter().filter(|i| !i.state.finished()).map(|i| i.id).collect();
        for id in ids {
            self.queue_cancel(id);
        }
    }

    pub fn queue_clear_finished(&mut self) {
        self.queue.retain(|i| !i.state.finished());
    }

    /// A job event that belongs to a queue row (true), or not (the print dialog's).
    pub(crate) fn queue_event(&mut self, job: u64, ev: &Event) -> bool {
        let Some(it) = self.queue_item_by_job(job) else { return false };
        match ev {
            Event::Rendering { done, total } => {
                it.state = ItemState::Scanning;
                it.fraction = *done as f32 / (*total).max(1) as f32 * 0.6;
            }
            Event::Sending { sent, total } => {
                it.state = ItemState::Sending;
                it.fraction = 0.6 + *sent as f32 / (*total).max(1) as f32 * 0.4;
            }
            Event::ScanWarning(w) => {
                if !it.warnings.contains(w) {
                    it.warnings.push(w.clone());
                }
            }
            Event::Mode { as_is } => it.as_is = Some(*as_is),
            Event::Sent { job_id } => {
                if let Some(id) = job_id {
                    it.note = t!("gui.queue.accepted", id = *id);
                }
            }
            Event::Info(_) | Event::State(_) => {}
        }
        true
    }

    /// A job result that belongs to a queue row (true), or not.
    pub(crate) fn queue_done(&mut self, job: u64, printer: &str, result: &Result<JobResult, Error>) -> bool {
        let Some(it) = self.queue_item_by_job(job) else { return false };
        match result {
            Ok(r) => {
                it.state = ItemState::Done;
                it.fraction = 1.0;
                it.note = match r.job_id {
                    Some(id) => t!("gui.queue.sent_job", id = id),
                    None => t!("gui.queue.sent"),
                };
                if it.as_is.is_none() {
                    it.as_is = Some(r.plan.mode == axross_printer_engine::Mode::AsIs);
                }
                self.send(Req::History);
                self.refresh(printer);
            }
            Err(Error::Cancelled) => {
                it.state = ItemState::Cancelled;
                it.note = t!("gui.queue.s_cancelled");
            }
            // a certificate question: the job is sent again after the answer
            Err(Error::Trust(_)) => {}
            Err(Error::Refused(r)) => {
                let (item, batch) = (it.id, it.batch);
                self.queue_refused(item, batch, job, printer, r.clone());
            }
            Err(e) => {
                it.state = ItemState::Failed;
                it.fraction = 0.0;
                it.note = axross_printer_core::text::sanitize(&e.to_string(), 300);
                self.send(Req::History);
            }
        }
        true
    }

    /// Strict mode stopped a file of the queue: named control is never sent
    /// from here; code that cannot be checked asks (for this file or the rest).
    fn queue_refused(&mut self, item: u64, batch: u64, job: u64, printer: &str, r: Refusal) {
        let Some(it) = self.queue.iter_mut().find(|i| i.id == item) else { return };
        match r.kind {
            RefusalKind::Control => {
                it.state = ItemState::Failed;
                it.note = t!(
                    "gui.queue.control_strict",
                    reasons = r.reasons.iter().take(2).cloned().collect::<Vec<_>>().join("; ")
                );
            }
            RefusalKind::DynamicCode => {
                it.state = ItemState::Asking;
                let remaining = self.queue.iter().filter(|i| i.batch == batch && i.state == ItemState::Waiting).count();
                let it = self.queue.iter().find(|i| i.id == item).expect("item");
                let req = PrintReq {
                    job,
                    printer: printer.to_string(),
                    path: it.path.clone(),
                    opts: it.opts.clone(),
                    allow_dynamic_ps: true,
                };
                let d = DynamicDialog {
                    req,
                    reasons: r.reasons,
                    more: r.more,
                    item: Some(item),
                    batch_remaining: remaining,
                };
                if self.dynamic.is_none() {
                    self.dynamic = Some(d);
                } else {
                    self.dynamic_queue.push_back(d);
                }
            }
        }
    }

    /// The answer of the dialog about a queue row's file. `rest`: also for
    /// the files of this batch that are still to come.
    pub fn queue_dynamic_decided(&mut self, allow: bool, rest: bool) {
        let Some(d) = self.dynamic.take() else { return };
        self.dynamic = self.dynamic_queue.pop_front();
        let Some(item) = d.item else { return };
        let Some(it) = self.queue.iter().find(|i| i.id == item) else { return };
        let batch = it.batch;
        if !allow {
            if let Some(it) = self.queue.iter_mut().find(|i| i.id == item) {
                it.state = ItemState::Failed;
                it.note = t!("gui.queue.declined");
            }
            return;
        }
        if rest && let Some(b) = self.batches.iter_mut().find(|b| b.id == batch) {
            b.allow_dynamic = true;
        }
        let job = self.id();
        let mut req = d.req;
        req.job = job;
        if let Some(it) = self.queue.iter_mut().find(|i| i.id == item) {
            it.job = Some(job);
            it.state = ItemState::Scanning;
            it.warnings.clear();
        }
        self.send(Req::Print { req, trust: Trust::default() });
    }

    /// A certificate question that will not be retried ends the row's job.
    pub(crate) fn queue_released(&mut self, job: u64, why: &str) {
        if let Some(it) = self.queue_item_by_job(job) {
            it.state = ItemState::Failed;
            it.note = why.to_string();
        }
    }

    /// Things that finished in the queue, for the header.
    pub fn queue_counts(&self) -> (usize, usize, usize, usize) {
        let n = |f: fn(ItemState) -> bool| self.queue.iter().filter(|i| f(i.state)).count();
        (
            n(|s| s == ItemState::Done),
            n(|s| s == ItemState::Failed),
            n(|s| s == ItemState::Cancelled),
            n(|s| !s.finished()),
        )
    }
}
