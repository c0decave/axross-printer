//! Quit on the desktop: the bar's *Quit*, Ctrl+Q (Cmd+Q on macOS) and the window's close button.
//! With no print job open the window closes at once; while a job is running or waiting the question
//! comes first (keep waiting / cancel the jobs and quit / quit anyway) and nothing closes until it is
//! answered - a queued job is never lost silently. An update being written asks too. Ctrl+Shift+Q and
//! Ctrl+Alt+Q ("@" on a German keyboard under Windows) are not Quit.

use crate::app::App;
use crate::queue::{ItemState, QItem};
use crate::testrig::Rig;
use crate::ui_tests::{harness, pump};
use egui::{Key, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

fn closed(h: &Harness<'static, App>) -> bool {
    h.output().viewport_output.values().any(|v| v.commands.iter().any(|c| matches!(c, egui::ViewportCommand::Close)))
}

fn close_held(h: &Harness<'static, App>) -> bool {
    h.output()
        .viewport_output
        .values()
        .any(|v| v.commands.iter().any(|c| matches!(c, egui::ViewportCommand::CancelClose)))
}

/// Whether the window was asked to close within `steps` frames.
fn closes_within(h: &mut Harness<'static, App>, steps: usize) -> bool {
    (0..steps).any(|_| {
        h.step();
        closed(h)
    })
}

/// One event, one frame (the harness keeps the last frame's output only): whether that frame closed.
fn send(h: &mut Harness<'static, App>, event: egui::Event) -> bool {
    h.event(event);
    h.step();
    closed(h)
}

fn q(pressed: bool, modifiers: Modifiers) -> egui::Event {
    egui::Event::Key { key: Key::Q, physical_key: None, pressed, repeat: false, modifiers }
}

/// Q pressed and let go with `m` held; whether it closed.
fn q_with(h: &mut Harness<'static, App>, m: Modifiers) -> bool {
    let down = send(h, egui::Event::ModifiersChanged(m));
    let pressed = send(h, q(true, m));
    let released = send(h, q(false, m));
    let up = send(h, egui::Event::ModifiersChanged(Modifiers::NONE));
    down | pressed | released | up | closes_within(h, 2)
}

/// The window's close button (or the desktop) asks the window to close: the frame that sees it.
fn close_button(h: &mut Harness<'static, App>) {
    h.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default().events.push(egui::ViewportEvent::Close);
    h.step();
}

fn click(h: &mut Harness<'static, App>, rect: egui::Rect) -> bool {
    let pos = rect.center();
    let button = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    send(h, egui::Event::PointerMoved(pos)) | send(h, button(true)) | send(h, button(false)) | closes_within(h, 2)
}

/// The button whose name starts with `name`.
fn button(h: &Harness<'static, App>, name: &str) -> egui::Rect {
    h.query_all_by_role(egui::accesskit::Role::Button)
        .find(|n| n.accesskit_node().label().unwrap_or_default().starts_with(name))
        .unwrap_or_else(|| panic!("no button {name}"))
        .rect()
}

fn window(rig: &Rig) -> Harness<'static, App> {
    let ctx = egui::Context::default();
    let mut h = harness(rig.app(&ctx));
    h.run_steps(3);
    h
}

/// A job that is not finished: it waits for an answer, so the queue does not send it anywhere.
fn open_job(h: &mut Harness<'static, App>, state: ItemState) {
    let id = h.state_mut().id();
    h.state_mut().queue.push(QItem {
        id,
        batch: 1,
        path: "/nonexistent/doc.pdf".into(),
        name: "doc.pdf".into(),
        printer: "nowhere".into(),
        opts: Default::default(),
        state,
        fraction: 0.0,
        job: None,
        note: String::new(),
        warnings: Vec::new(),
        details: false,
        as_is: None,
    });
}

#[test]
fn the_bars_quit_closes_the_window_when_no_job_is_open() {
    let rig = Rig::new("quit-bar");
    let mut h = window(&rig);
    assert!(!closes_within(&mut h, 2), "closed by itself");
    let at = button(&h, "Quit");
    assert!(click(&mut h, at), "Quit closed nothing");
    assert!(!h.state().quit.asking);
}

#[test]
fn ctrl_q_quits_but_not_with_shift_or_alt() {
    let rig = Rig::new("quit-keys");
    let mut h = window(&rig);
    assert!(!q_with(&mut h, Modifiers::NONE), "Q alone closed the window");
    assert!(!q_with(&mut h, Modifiers::COMMAND | Modifiers::SHIFT), "Ctrl+Shift+Q closed the window");
    assert!(!q_with(&mut h, Modifiers::COMMAND | Modifiers::ALT), "Ctrl+Alt+Q closed the window");
    assert!(q_with(&mut h, Modifiers::COMMAND), "Ctrl+Q closed nothing");
}

#[test]
fn the_window_s_close_button_closes_when_no_job_is_open() {
    let rig = Rig::new("quit-close");
    let mut h = window(&rig);
    close_button(&mut h);
    assert!(!close_held(&h), "the close was held with nothing to ask about");
    assert!(!h.state().quit.asking);
}

#[test]
fn an_open_job_asks_first_by_the_button_the_keys_and_the_close_button() {
    let rig = Rig::new("quit-ask");
    let mut h = window(&rig);
    open_job(&mut h, ItemState::Asking);
    h.run_steps(2);
    assert_eq!(h.state().unfinished_jobs(), 1);
    // the bar's button
    let at = button(&h, "Quit");
    assert!(!click(&mut h, at), "Quit closed past the question");
    h.run_steps(2);
    assert!(h.state().quit.asking);
    h.get_by_label("Print jobs are not finished");
    h.get_by_label("1 print job is still running or waiting. If you quit now, it is not finished and not printed.");
    // keep waiting: the window stays, nothing was cancelled
    let at = button(&h, "Keep waiting");
    assert!(!click(&mut h, at));
    h.run_steps(2);
    assert!(!h.state().quit.asking);
    assert_eq!(h.state().unfinished_jobs(), 1, "the job was lost");
    // Ctrl+Q asks again
    assert!(!q_with(&mut h, Modifiers::COMMAND), "Ctrl+Q closed past the question");
    assert!(h.state().quit.asking);
    let at = button(&h, "Keep waiting");
    click(&mut h, at);
    h.run_steps(2);
    assert!(!h.state().quit.asking);
    // the close button is held, the question comes
    close_button(&mut h);
    assert!(close_held(&h), "the close button was not held");
    h.run_steps(2);
    assert!(h.state().quit.asking);
    // quit anyway: the window closes, the job is not cancelled by it
    let at = button(&h, "Quit anyway");
    assert!(click(&mut h, at), "Quit anyway closed nothing");
    assert!(h.state().quit.allow);
}

#[test]
fn cancelling_the_jobs_ends_them_and_then_quits() {
    let rig = Rig::new("quit-cancel");
    let mut h = window(&rig);
    open_job(&mut h, ItemState::Asking);
    open_job(&mut h, ItemState::Waiting);
    h.run_steps(1);
    assert_eq!(h.state().unfinished_jobs(), 2);
    let at = button(&h, "Quit");
    click(&mut h, at);
    h.run_steps(2);
    h.get_by_label(
        "2 print jobs are still running or waiting. If you quit now, they are not finished and not printed.",
    );
    let at = button(&h, "Cancel the jobs and quit");
    let shut = click(&mut h, at);
    // (the rows are cancelled at once; the window goes when no job is open)
    assert!(shut || closes_within(&mut h, 20), "the window did not close after the jobs were cancelled");
    assert!(h.state().queue.iter().all(|i| i.state == ItemState::Cancelled), "a job was left behind");
}

#[test]
fn a_question_whose_jobs_end_meanwhile_goes_on_to_quit() {
    let rig = Rig::new("quit-ends");
    let mut h = window(&rig);
    open_job(&mut h, ItemState::Asking);
    let at = button(&h, "Quit");
    click(&mut h, at);
    h.run_steps(2);
    assert!(h.state().quit.asking);
    for it in &mut h.state_mut().queue {
        it.state = ItemState::Done;
    }
    assert!(closes_within(&mut h, 3), "the quit asked for was dropped");
}

#[test]
fn an_update_being_written_asks_too_and_a_signal_does_not_hold_it() {
    let rig = Rig::new("quit-update");
    let mut h = window(&rig);
    h.state_mut().updater.pretend_downloading();
    close_button(&mut h);
    assert!(close_held(&h), "the close was not held while an update is written");
    h.run_steps(2);
    h.get_by_label("An update is under way");
    let at = button(&h, "Quit anyway");
    assert!(click(&mut h, at));
    // (over: nothing is cut off any more)
    let rig = Rig::new("quit-update-over");
    let mut h = window(&rig);
    h.state_mut().updater.pretend_downloading();
    h.state_mut().updater.pretend_idle();
    close_button(&mut h);
    assert!(!close_held(&h));
}

#[test]
fn the_quit_shortcut_is_the_command_key() {
    // Ctrl on Linux and Windows, Cmd on macOS: the same as the other tools
    assert_eq!(crate::quit::QUIT.modifiers, Modifiers::COMMAND);
    assert_eq!(crate::quit::QUIT.logical_key, Key::Q);
    // and a window with no pending job is found asking nothing at the start
    let rig = Rig::new("quit-start");
    let mut h = window(&rig);
    assert!(pump(&mut h, 1, |a| !a.quit.asking));
}
