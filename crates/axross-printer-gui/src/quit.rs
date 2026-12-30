//! Quitting: the top bar's Quit, Ctrl+Q (Cmd+Q on macOS) and the window's close button all come
//! here. While print jobs are running or waiting - or an update is being written - the program asks
//! first (keep waiting / cancel the jobs and quit / quit anyway): a queued job is never lost without
//! the user having said so. The way out is the window's own close, so the run ends in the log as a
//! clean exit (main marks it).

use crate::app::App;
use crate::worker::Req;
use egui::{Key, RichText};
use std::time::{Duration, Instant};

/// Quit: Ctrl+Q (Cmd+Q on macOS).
pub const QUIT: egui::KeyboardShortcut = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, Key::Q);

/// How long the jobs get to end after they were cancelled, before the program quits anyway.
const CANCEL_GRACE: Duration = Duration::from_secs(5);

/// Quit's keys pressed this frame, taken from the events: Ctrl+Q (Cmd+Q) exactly - not with Shift or
/// Alt as well (Ctrl+Alt+Q is how "@" is typed on a German keyboard under Windows).
pub fn take_quit(i: &mut egui::InputState) -> bool {
    let mut found = false;
    i.events.retain(|e| {
        let quit = matches!(
            e,
            egui::Event::Key { key: Key::Q, pressed: true, modifiers, .. } if modifiers.matches_exact(QUIT.modifiers)
        );
        found |= quit;
        !quit
    });
    found
}

/// What the quit question is about.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QuitState {
    /// The question is shown.
    pub asking: bool,
    /// "Quit anyway" or the end of a cancellation was given: the next close goes through.
    pub allow: bool,
    /// The jobs were cancelled: quit as soon as they ended (or after the grace time).
    pub cancelling: Option<Instant>,
    /// The jobs were cancelled for *Restart now*: the new program starts when they ended.
    pub cancelling_for_restart: bool,
}

impl App {
    /// Print jobs not finished: sending, waiting, asked about - those of the queue and the print dialog's.
    pub fn unfinished_jobs(&self) -> usize {
        self.queue.iter().filter(|i| !i.state.finished()).count()
            + usize::from(self.print.as_ref().is_some_and(|p| p.job.is_some()))
    }

    /// Whether quitting needs a question first, and why not (nothing to ask: None).
    fn quit_cuts_off(&self) -> bool {
        self.unfinished_jobs() > 0 || self.updater.quit_cuts_off().is_some()
    }

    /// Quit (the bar's button, Ctrl+Q / Cmd+Q): the window closes as by its close button.
    pub fn request_quit(&mut self, ctx: &egui::Context) {
        if self.quit_cuts_off() && !self.quit.allow {
            self.ask_quit(ctx);
        } else {
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
        }
    }

    /// The question before quitting (the window brought up: it may be minimised).
    fn ask_quit(&mut self, ctx: &egui::Context) {
        self.quit.asking = true;
        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Focus);
        ctx.request_repaint();
    }

    /// The window's close (its button, the desktop) while jobs are not finished or an update is
    /// written: asked first - a signal's never (a logout is not held up by a question).
    pub(crate) fn hold_close(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested())
            && self.quit_cuts_off()
            && !self.quit.allow
            && !crate::signals::ended_by_signal()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.ask_quit(ctx);
        }
    }

    /// Ctrl+Q / Cmd+Q, each frame (also from a text field or a dialog: no field takes it).
    pub(crate) fn quit_keys(&mut self, ctx: &egui::Context) {
        // (egui's own Quit keys off: Ctrl+Q - with Shift or Alt as well - closed the window past the
        // question and the exact keys; Quit's keys are the window's: `take_quit`)
        if ctx.options(|o| !o.quit_shortcuts.is_empty()) {
            ctx.options_mut(|o| o.quit_shortcuts.clear());
        }
        if ctx.input_mut(take_quit) {
            self.request_quit(ctx);
        }
    }

    /// Cancel every job that is not finished; the jobs end through the worker's answers.
    pub(crate) fn cancel_all_jobs(&mut self) {
        self.queue_cancel_all();
        if let Some(job) = self.print.as_ref().and_then(|p| p.job) {
            self.send(Req::CancelJob(job));
        }
    }

    /// The question: keep waiting (the focus on it: Enter or Escape keep the window), cancel the
    /// jobs and quit, or quit anyway.
    pub(crate) fn quit_dialog(&mut self, ctx: &egui::Context) {
        self.restart_dialog(ctx);
        // (the new version is up and the window was kept for its jobs: it goes when they ended)
        if self.updater.handed_over() && !self.quit.allow && !self.quit.asking && self.unfinished_jobs() == 0 {
            self.quit.allow = true;
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
            return;
        }
        // (cancelled jobs: quit when they ended, or when the grace time is over)
        if let Some(since) = self.quit.cancelling {
            if self.unfinished_jobs() == 0 || since.elapsed() >= CANCEL_GRACE {
                self.quit.cancelling = None;
                self.quit.asking = false;
                self.quit.allow = true;
                ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
                return;
            }
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if !self.quit.asking {
            return;
        }
        // (nothing is cut off any more - the jobs ended, the update over - while the question stood:
        // the quit asked for goes on, never dropped)
        if !self.quit_cuts_off() && self.quit.cancelling.is_none() {
            self.quit.asking = false;
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
            return;
        }
        let p = if self.dark { crate::theme::DARK } else { crate::theme::LIGHT };
        let jobs = self.unfinished_jobs();
        let update = self.updater.quit_cuts_off();
        let cancelling = self.quit.cancelling.is_some();
        let mut answer = None;
        egui::Modal::new(egui::Id::unique("axp-quit-ask")).show(ctx, |ui| {
            ui.set_max_width(440.0);
            let title = if jobs > 0 { t!("gui.quit.title") } else { t!("gui.quit.update_title") };
            ui.label(RichText::new(title).strong().color(p.ink));
            ui.add_space(6.0);
            if jobs > 0 {
                ui.label(t!("gui.quit.body", count = jobs));
            }
            if let Some(why) = &update {
                ui.label(why);
            }
            if cancelling {
                ui.label(RichText::new(t!("gui.quit.cancelling")).color(p.muted));
            }
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                let wait = ui.button(t!("gui.quit.wait"));
                if ui.memory(|m| m.focused().is_none()) {
                    wait.request_focus();
                }
                if wait.clicked() {
                    answer = Some(Answer::Wait);
                }
                if jobs > 0 && !cancelling && ui.button(t!("gui.quit.cancel_jobs")).clicked() {
                    answer = Some(Answer::CancelJobs);
                }
                if ui.button(t!("gui.quit.anyway")).clicked() {
                    answer = Some(Answer::Anyway);
                }
            });
            if ui.input(|i| i.key_pressed(Key::Escape)) {
                answer = Some(Answer::Wait);
            }
        });
        match answer {
            Some(Answer::Anyway) => {
                self.quit.asking = false;
                self.quit.allow = true;
                ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
            }
            Some(Answer::CancelJobs) => {
                self.cancel_all_jobs();
                self.quit.cancelling = Some(Instant::now());
            }
            Some(Answer::Wait) => {
                self.quit.asking = false;
                self.quit.cancelling = None;
            }
            None => {}
        }
    }

    /// *Restart now*: the new program is started only when no print job is unfinished - it must
    /// find nothing half done, and this window must not be left to send beside it. With jobs, asked
    /// first: keep waiting, or cancel them and restart (never a restart over a job).
    fn restart_dialog(&mut self, ctx: &egui::Context) {
        // (a quit asked for meanwhile wins)
        if self.quit.asking {
            self.updater.restart_put_off();
        }
        if !self.updater.restart_asked() {
            self.quit.cancelling_for_restart = false;
            return;
        }
        let jobs = self.unfinished_jobs();
        if jobs == 0 {
            self.updater.restart_now(ctx);
            return;
        }
        let p = if self.dark { crate::theme::DARK } else { crate::theme::LIGHT };
        let cancelling = self.quit.cancelling_for_restart;
        let (mut wait, mut cancel) = (false, false);
        egui::Modal::new(egui::Id::unique("axp-restart-ask")).show(ctx, |ui| {
            ui.set_max_width(440.0);
            ui.label(RichText::new(t!("gui.quit.title")).strong().color(p.ink));
            ui.add_space(6.0);
            ui.label(t!("gui.quit.restart_body", count = jobs));
            if cancelling {
                ui.label(RichText::new(t!("gui.quit.restart_cancelling")).color(p.muted));
            }
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                let button = ui.button(t!("gui.quit.wait"));
                if ui.memory(|m| m.focused().is_none()) {
                    button.request_focus();
                }
                wait = button.clicked();
                cancel = !cancelling && ui.button(t!("gui.quit.cancel_restart")).clicked();
            });
            wait |= ui.input(|i| i.key_pressed(Key::Escape));
        });
        if wait {
            self.updater.restart_put_off();
            self.quit.cancelling_for_restart = false;
        } else if cancel {
            self.cancel_all_jobs();
            self.quit.cancelling_for_restart = true;
        }
    }
}

enum Answer {
    Wait,
    CancelJobs,
    Anyway,
}
