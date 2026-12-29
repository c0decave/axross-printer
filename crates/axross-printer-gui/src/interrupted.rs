//! Print jobs that are not finished when the program ends. The window asks first when it can (see
//! quit.rs), but a SIGTERM or SIGINT (a logout, `kill`), the macOS Dock's Quit and "quit anyway"
//! end the program with jobs still open. Nothing is lost silently then: the names are written to
//! the log (warn level), the open jobs are cancelled so that no stream is cut off in the middle
//! when the worker still gets to it, and the names are kept in the store, so that the next start
//! says which jobs were interrupted and the history lists them as "interrupted".

use crate::app::App;
use crate::queue::ItemState;
use axross_printer_core::store::{InterruptedJob, Store};

/// How many names the log line spells out.
const LOGGED_NAMES: usize = 20;

/// The log line for jobs that were dropped (English: the log is not translated).
pub(crate) fn dropped_line(jobs: &[InterruptedJob]) -> String {
    let names: Vec<String> =
        jobs.iter().take(LOGGED_NAMES).map(|j| format!("{:?} on {:?}", j.name, j.printer)).collect();
    let more = jobs.len().saturating_sub(LOGGED_NAMES);
    let tail = if more > 0 { format!(" and {more} more") } else { String::new() };
    format!(
        "{} print job{} not finished when the program ended: {}{}",
        jobs.len(),
        if jobs.len() == 1 { " was" } else { "s were" },
        names.join(", "),
        tail
    )
}

/// What is dropped: log it, and keep the names in `store`. Returns the jobs.
pub(crate) fn note_dropped(jobs: &[InterruptedJob], store: &Store) {
    if jobs.is_empty() {
        return;
    }
    log::warn!("{}", dropped_line(jobs));
    if let Err(e) = store.add_interrupted(jobs) {
        log::warn!("the interrupted print jobs could not be noted for the next start: {e}");
    }
}

/// The first five names, and how many more there are.
fn names_of(jobs: &[&InterruptedJob]) -> String {
    let mut names = jobs.iter().take(5).map(|j| j.name.as_str()).collect::<Vec<_>>().join(", ");
    if jobs.len() > 5 {
        names.push_str(&format!(" +{}", jobs.len() - 5));
    }
    names
}

impl App {
    /// The jobs that are not finished: sending, waiting, asked about.
    pub(crate) fn unfinished_list(&self) -> Vec<InterruptedJob> {
        let mut v: Vec<InterruptedJob> = self
            .queue
            .iter()
            .filter(|i| !i.state.finished())
            // (scanning counts as started: the worker may be sending before the window hears of it;
            // waiting and asked-about jobs have sent nothing)
            .map(|i| InterruptedJob {
                name: i.name.clone(),
                printer: i.printer.clone(),
                started: matches!(i.state, ItemState::Scanning | ItemState::Sending),
            })
            .collect();
        if let Some(p) = self.print.as_ref().filter(|p| p.job.is_some()) {
            let name = std::path::Path::new(&p.path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| p.path.clone());
            v.push(InterruptedJob { name, printer: p.printer.clone(), started: true });
        }
        v
    }

    /// The program ends (every way out: the close button, a signal, the Dock's Quit, "quit
    /// anyway"): what is not finished is logged, cancelled and kept for the next start.
    pub(crate) fn drop_unfinished(&mut self) {
        let jobs = self.unfinished_list();
        if jobs.is_empty() {
            return;
        }
        note_dropped(&jobs, &axross_printer_core::store::Store::at(&self.store_dir));
        self.cancel_all_jobs();
    }

    /// The start finds jobs the last run did not finish: said, once.
    pub(crate) fn say_interrupted(&mut self, jobs: &[InterruptedJob]) {
        if jobs.is_empty() {
            return;
        }
        let (started, waiting): (Vec<_>, Vec<_>) = jobs.iter().partition(|j| j.started);
        let mut said = Vec::new();
        if !started.is_empty() {
            said.push(t!("gui.interrupted_started", count = started.len(), names = names_of(&started)));
        }
        if !waiting.is_empty() {
            said.push(t!("gui.interrupted", count = waiting.len(), names = names_of(&waiting)));
        }
        // (not a toast: on a slow start, or under another message, nobody would see it)
        self.lasting = Some(said.join(" "));
        self.show_history = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n_tests::{child_lang, in_child};
    use crate::queue::QItem;
    use crate::testrig::Rig;
    use crate::ui_tests::{harness, pump};
    use axross_printer_core::i18n::Lang;
    use std::sync::Mutex;

    static LOGGED: Mutex<Vec<String>> = Mutex::new(Vec::new());

    struct Capture;
    impl log::Log for Capture {
        fn enabled(&self, _: &log::Metadata) -> bool {
            true
        }
        fn log(&self, r: &log::Record) {
            LOGGED.lock().unwrap().push(format!("{} {}", r.level(), r.args()));
        }
        fn flush(&self) {}
    }

    fn capture() {
        let _ = log::set_logger(&Capture);
        log::set_max_level(log::LevelFilter::Warn);
    }

    fn job(name: &str) -> InterruptedJob {
        InterruptedJob { name: name.into(), printer: "office".into(), started: false }
    }

    fn open_job(h: &mut egui_kittest::Harness<'static, App>, name: &str) {
        let id = h.state_mut().id();
        h.state_mut().queue.push(QItem {
            id,
            batch: 1,
            path: format!("/nonexistent/{name}"),
            name: name.into(),
            printer: "office".into(),
            opts: Default::default(),
            state: ItemState::Asking,
            fraction: 0.0,
            job: None,
            note: String::new(),
            warnings: Vec::new(),
            details: false,
            as_is: None,
        });
    }

    #[test]
    fn the_log_line_names_the_count_and_the_jobs_in_english() {
        assert_eq!(
            dropped_line(&[job("a.pdf")]),
            "1 print job was not finished when the program ended: \"a.pdf\" on \"office\""
        );
        let many: Vec<_> = (0..25).map(|i| job(&format!("f{i}.pdf"))).collect();
        let line = dropped_line(&many);
        assert!(line.starts_with("25 print jobs were not finished"), "{line}");
        assert!(
            line.contains("\"f19.pdf\"") && !line.contains("\"f20.pdf\"") && line.ends_with(" and 5 more"),
            "{line}"
        );
    }

    #[test]
    fn a_program_that_ends_with_open_jobs_logs_them_and_the_next_start_says_so() {
        capture();
        let rig = Rig::new("interrupted");
        {
            let ctx = egui::Context::default();
            let mut h = harness(rig.app(&ctx));
            h.run_steps(2);
            open_job(&mut h, "invoice-unique-7.pdf");
            open_job(&mut h, "photo.png");
            // the way out of a SIGTERM, the Dock's Quit and "quit anyway": eframe's on_exit
            eframe::App::on_exit(h.state_mut(), None);
        }
        let logged = LOGGED.lock().unwrap().clone();
        assert!(
            logged.iter().any(|l| l.starts_with("WARN 2 print jobs were not finished")
                && l.contains("invoice-unique-7.pdf")
                && l.contains("photo.png")),
            "{logged:?}"
        );
        // kept for the next start
        assert_eq!(
            std::fs::read_dir(rig.dir.join("cfg"))
                .unwrap()
                .flatten()
                .filter(|e| e.file_name() == "interrupted.toml")
                .count(),
            1
        );
        // the next start says it once, and the history lists them as interrupted
        let ctx = egui::Context::default();
        let mut h = harness(rig.app(&ctx));
        assert!(
            pump(&mut h, 20, |a| a.lasting.as_ref().is_some_and(|t| t.contains("2 print jobs had not been started"))),
            "no notice"
        );
        let toast = h.state().lasting.clone().unwrap();
        assert!(toast.contains("invoice-unique-7.pdf") && toast.contains("photo.png"), "{toast}");
        assert!(pump(&mut h, 20, |a| a.history.iter().filter(|e| e.result == "interrupted").count() == 2));
        assert!(!rig.dir.join("cfg/interrupted.toml").exists(), "said once");
        let mut h2 = harness(rig.app(&egui::Context::default()));
        h2.run_steps(5);
        assert_eq!(h2.state().lasting, None);
    }

    #[test]
    fn a_job_that_had_started_may_have_printed_one_that_had_not_was_not() {
        for lang in Lang::ALL {
            in_child(lang, "interrupted::tests::child_notice");
        }
    }

    /// One language, in a process of its own (the language is a process-wide setting).
    #[test]
    fn child_notice() {
        let Some(lang) = child_lang() else { return };
        {
            let rig = Rig::new(&format!("interrupted-{}", lang.code()));
            let printer = axross_printer_testkit::fake9100::Fake9100::start();
            rig.save_raw("office", &printer.uri(), axross_printer_core::Language::PostScript);
            {
                let ctx = egui::Context::default();
                let mut h = harness(rig.app(&ctx));
                h.run_steps(2);
                open_job(&mut h, "sending-1.pdf");
                open_job(&mut h, "scanning-2.pdf");
                open_job(&mut h, "waiting-3.pdf");
                open_job(&mut h, "asking-4.pdf");
                let q = &mut h.state_mut().queue;
                q[0].state = ItemState::Sending;
                q[1].state = ItemState::Scanning;
                q[2].state = ItemState::Waiting;
                eframe::App::on_exit(h.state_mut(), None);
            }
            // the next start, in this language
            axross_printer_core::i18n::set_lang(lang);
            let mut h = harness(rig.app(&egui::Context::default()));
            assert!(pump(&mut h, 20, |a| a.lasting.as_ref().is_some_and(|t| t.contains("sending-1.pdf"))), "{lang:?}");
            let toast = h.state().lasting.clone().unwrap();
            let started = t!("gui.interrupted_started", count = 2, names = "sending-1.pdf, scanning-2.pdf");
            let not = t!("gui.interrupted", count = 2, names = "waiting-3.pdf, asking-4.pdf");
            assert_eq!(toast, format!("{started} {not}"), "{lang:?}");
            assert_ne!(started, t!("gui.interrupted", count = 2, names = "sending-1.pdf, scanning-2.pdf"));
            // nothing is sent again by itself
            h.run_steps(20);
            std::thread::sleep(std::time::Duration::from_millis(300));
            h.run_steps(5);
            assert!(h.state().queue.is_empty() && h.state().print.is_none(), "{lang:?}");
            // another message does not take its place; it stays until it is closed
            h.state_mut().say(true, "another message");
            h.run_steps(3);
            assert_eq!(h.state().lasting.as_deref(), Some(toast.as_str()), "{lang:?}");
            use egui_kittest::kittest::Queryable;
            h.get_by_label(&toast);
            h.get_by_label("another message");
            h.state_mut().toast = None;
            h.run_steps(2);
            h.get_by_label("x").click();
            h.run_steps(2);
            assert_eq!(h.state().lasting, None, "{lang:?}: closed");
            assert!(printer.jobs().is_empty(), "{lang:?}");
        }
    }

    #[test]
    fn finished_jobs_and_no_jobs_are_not_dropped() {
        let rig = Rig::new("interrupted-none");
        let ctx = egui::Context::default();
        let mut h = harness(rig.app(&ctx));
        h.run_steps(2);
        open_job(&mut h, "done.pdf");
        h.state_mut().queue[0].state = ItemState::Done;
        eframe::App::on_exit(h.state_mut(), None);
        assert!(!rig.dir.join("cfg/interrupted.toml").exists());
    }
}
