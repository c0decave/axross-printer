//! The updater of the window against a fake GitHub (the update crate's `testing`): the release is
//! signed by a key made for the test, served from memory, never from the network. Off asks nothing;
//! Notify says; Install puts in place without a restart; a bad signature, an old release, a new
//! program that does not start - nothing is put in place.

use crate::app::App;
#[cfg(unix)]
use crate::queue::{ItemState, QItem};
use crate::testrig::Rig;
use crate::ui_tests::{harness, pump};
use crate::updater::{Source, Stage, Updater};
#[cfg(unix)]
use axross_printer_update::Installed;
use axross_printer_update::testing::{FakeGitHub, Key, PROGRAM, Scratch, install_of, keypair, public, release_named};
use axross_printer_update::{LATEST_URL, Product, UpdateMode, Version, Web};
#[cfg(unix)]
use egui_kittest::Harness;
#[cfg(unix)]
use egui_kittest::kittest::Queryable;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

const NAME: &str = "axross-printer-gui-99.0.0-linux-x86_64";

fn updater(
    dir: &Path,
    github: Arc<FakeGitHub>,
    key: &Key,
    self_test: fn(Product, &Path, Version) -> Result<(), String>,
) -> Updater {
    Updater::with_source(
        install_of(Product::Gui, dir),
        Source { web: github, keys: vec![public(key)], cache: dir.join("cache"), self_test, current: Version(0, 1, 0) },
    )
}

fn gui_release(github: &FakeGitHub, key: &Key) {
    release_named(github, key, NAME);
}

/// Frames until the updater rests (no thread at work), at most 10 s.
fn until_rest(u: &mut Updater, ctx: &egui::Context, mode: UpdateMode) {
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end {
        u.tick(ctx, mode);
        u.poll(ctx);
        if !matches!(u.stage, Stage::Checking | Stage::Downloading(_)) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("the updater still works: {:?}", u.stage);
}

fn old(dir: &Path) -> Vec<u8> {
    std::fs::read(dir.join("axross-printer-gui")).unwrap()
}

const OLD: &[u8] = b"the old axross-printer";

#[test]
fn installed_by_itself_and_nothing_restarted() {
    axross_printer_core::use_english_for_tests();
    let dir = Scratch::new("gui-update-auto");
    let github = Arc::new(FakeGitHub::default());
    let key = keypair();
    gui_release(&github, &key);
    let mut u = updater(&dir, github.clone(), &key, |_, _, _| Ok(()));
    let ctx = egui::Context::default();
    until_rest(&mut u, &ctx, UpdateMode::Install);
    assert!(matches!(u.stage, Stage::Ready(_)), "{:?}", u.stage);
    assert_eq!(old(&dir), PROGRAM);
    assert!(dir.join("axross-printer-gui.previous").exists(), "the old one kept");
    let said = u.take_notice().unwrap_or_default();
    assert!(said.contains("installed") && said.contains("next start"), "{said}");
    assert!(!u.closing(), "the program was closed");
    // and no second check before a day is over
    let asked = github.asked().len();
    for _ in 0..5 {
        u.tick(&ctx, UpdateMode::Install);
        u.poll(&ctx);
    }
    assert_eq!(github.asked().len(), asked);
}

#[test]
fn said_when_one_is_out_and_nothing_fetched_and_off_asks_nothing() {
    axross_printer_core::use_english_for_tests();
    let dir = Scratch::new("gui-update-notify");
    let github = Arc::new(FakeGitHub::default());
    let key = keypair();
    gui_release(&github, &key);
    let mut u = updater(&dir, github.clone(), &key, |_, _, _| Ok(()));
    let ctx = egui::Context::default();
    until_rest(&mut u, &ctx, UpdateMode::Notify);
    assert!(matches!(u.stage, Stage::Available(_)), "{:?}", u.stage);
    assert!(u.take_notice().unwrap_or_default().contains("99.0.0 is out"));
    assert_eq!(old(&dir), OLD);
    assert!(github.asked().iter().all(|u| u == LATEST_URL), "{:?}", github.asked());
    // off: nothing asked at all, however many frames
    let quiet = Arc::new(FakeGitHub::default());
    let mut off = updater(&dir, quiet.clone(), &key, |_, _, _| Ok(()));
    for _ in 0..20 {
        off.tick(&ctx, UpdateMode::Off);
        off.poll(&ctx);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(quiet.asked().is_empty());
}

#[test]
fn installed_by_itself_only_when_every_check_holds() {
    axross_printer_core::use_english_for_tests();
    let key = keypair();
    let ctx = egui::Context::default();
    // another key
    let dir = Scratch::new("gui-update-badsig");
    let github = Arc::new(FakeGitHub::default());
    gui_release(&github, &keypair());
    let mut u = updater(&dir, github, &key, |_, _, _| Ok(()));
    until_rest(&mut u, &ctx, UpdateMode::Install);
    assert_eq!(old(&dir), OLD);
    assert!(!dir.join("axross-printer-gui.previous").exists());
    // no downgrade: the running version as new as the release
    let dir = Scratch::new("gui-update-old");
    let github = Arc::new(FakeGitHub::default());
    gui_release(&github, &key);
    let mut u = Updater::with_source(
        install_of(Product::Gui, &dir),
        Source {
            web: github,
            keys: vec![public(&key)],
            cache: dir.join("cache"),
            self_test: |_, _, _| Ok(()),
            current: Version(99, 0, 0),
        },
    );
    until_rest(&mut u, &ctx, UpdateMode::Install);
    assert_eq!(old(&dir), OLD);
    // the new program does not start here: the old one kept (its self-test)
    let dir = Scratch::new("gui-update-selftest");
    let github = Arc::new(FakeGitHub::default());
    gui_release(&github, &key);
    let mut u = updater(&dir, github, &key, |_, _, _| Err("it does not start here".into()));
    until_rest(&mut u, &ctx, UpdateMode::Install);
    assert_eq!(old(&dir), OLD);
    assert!(u.take_notice().unwrap_or_default().contains("not installed"));
    assert!(!u.closing());
}

/// No usable key pinned (the placeholder, a weak key): nothing is asked, even asked for by hand.
#[test]
fn with_no_usable_key_nothing_is_asked() {
    let dir = Scratch::new("gui-update-nokey");
    let github = Arc::new(FakeGitHub::default());
    let key = keypair();
    gui_release(&github, &key);
    let mut u = Updater::with_source(
        install_of(Product::Gui, &dir),
        Source {
            web: github.clone(),
            keys: vec![[0u8; 32]],
            cache: dir.join("cache"),
            self_test: |_, _, _| Ok(()),
            current: Version(0, 1, 0),
        },
    );
    let before = github.asked().len();
    let ctx = egui::Context::default();
    for mode in [UpdateMode::Notify, UpdateMode::Install] {
        u.tick(&ctx, mode);
        u.poll(&ctx);
    }
    u.check(&ctx);
    std::thread::sleep(Duration::from_millis(100));
    u.poll(&ctx);
    assert_eq!(github.asked().len(), before, "{:?}", github.asked());
    assert!(matches!(u.stage, Stage::Idle));
}

/// The real source is the pinned key and GitHub: this build's own updater is off until the release key
/// is pinned, and a program that runs from a build folder is never replaced.
#[test]
fn the_default_source_pins_the_release_keys_and_a_test_binary_is_a_source_build() {
    let s = Source::default();
    assert_eq!(s.keys, axross_printer_update::TRUSTED_KEYS.to_vec());
    let _ = Web::default();
    let u = Updater::default();
    assert!(u.target().to_string_lossy().contains("axross-printer-gui"), "{:?}", u.target());
}

/// The setting's three words in the About window are saved; Off is the default and asks nothing.
#[test]
fn the_setting_is_off_by_default_and_chosen_in_the_about_window() {
    let rig = Rig::new("update-setting");
    let ctx = egui::Context::default();
    let mut h = harness(rig.app(&ctx));
    assert!(pump(&mut h, 5, |a: &App| !a.printers.is_empty() || a.history.is_empty()));
    assert_eq!(h.state().settings.update_mode, "off");
    h.get_by_label("About").click();
    h.step();
    h.step();
    h.get_by_label("Say when one is out").click();
    h.step();
    h.step();
    assert_eq!(h.state().settings.update_mode, "notify");
    // saved to settings.toml by the worker
    assert!(pump(&mut h, 5, |_| { rig.store().load_settings().is_ok_and(|s| s.update_mode == "notify") }));
}

#[test]
fn asking_again_keeps_restart_now_and_the_saved_file() {
    axross_printer_core::use_english_for_tests();
    let dir = Scratch::new("gui-update-again");
    let github = Arc::new(FakeGitHub::default());
    let key = keypair();
    gui_release(&github, &key);
    let mut u = updater(&dir, github.clone(), &key, |_, _, _| Ok(()));
    let ctx = egui::Context::default();
    until_rest(&mut u, &ctx, UpdateMode::Install);
    assert!(matches!(u.stage, Stage::Ready(_)), "{:?}", u.stage);
    let asked = github.asked().len();
    u.check(&ctx);
    until_rest(&mut u, &ctx, UpdateMode::Off);
    assert!(matches!(u.stage, Stage::Ready(_)), "{:?}", u.stage);
    assert_eq!(github.asked().len(), asked);
    u.stage = Stage::Saved(dir.join("x"), Version(99, 0, 0));
    u.check(&ctx);
    assert!(matches!(u.stage, Stage::Saved(..)), "{:?}", u.stage);
}

/// A window whose update put `body` (a script) in place, ready for *Restart now*, the Updates window
/// open. Returns the script's path.
#[cfg(unix)]
fn ready(h: &mut Harness<'static, App>, dir: &Path, body: &str) -> std::path::PathBuf {
    let target = dir.join("axross-printer-gui");
    let body = format!("echo \"$@\" >> '{}'\n{body}", dir.join("started").display());
    axross_printer_update::testing::write_script(&target, &body);
    let previous = dir.join("axross-printer-gui.previous");
    std::fs::write(&previous, b"the old axross-printer").unwrap();
    let hex = axross_printer_update::testing::sha(&std::fs::read(&target).unwrap());
    let sha256 = std::array::from_fn(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap());
    let u = &mut h.state_mut().updater;
    *u = Updater::with_source(install_of_kept(dir), Source { keys: vec![public(&keypair())], ..Source::default() });
    u.stage = Stage::Ready(Installed { path: target.clone(), previous, sha256, version: Version(99, 0, 0) });
    u.open = true;
    h.run_steps(3);
    target
}

/// [`install_of`] without writing over the program there.
#[cfg(unix)]
fn install_of_kept(dir: &Path) -> axross_printer_update::Install {
    let target = dir.join("axross-printer-gui");
    axross_printer_update::detect(Product::Gui, "linux", "x86_64", &target, None, None)
}

#[cfg(unix)]
fn started(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("started")).unwrap_or_default()
}

/// Frames until `done`, at most 20 s; whether the window was asked to close on the way.
#[cfg(unix)]
fn frames_until(h: &mut Harness<'static, App>, done: impl Fn(&App, bool) -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(20);
    let mut closed = false;
    loop {
        h.step();
        closed |= h
            .output()
            .viewport_output
            .values()
            .any(|v| v.commands.iter().any(|c| matches!(c, egui::ViewportCommand::Close)));
        if done(h.state(), closed) {
            return closed;
        }
        assert!(Instant::now() < end, "{:?}", h.state().updater.stage);
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(unix)]
fn waiting_job(h: &mut Harness<'static, App>) {
    let id = h.state_mut().id();
    h.state_mut().queue.push(QItem {
        id,
        batch: 1,
        path: "/nonexistent/doc.pdf".into(),
        name: "doc.pdf".into(),
        printer: "nowhere".into(),
        opts: Default::default(),
        // (asked about: the queue does not send it anywhere)
        state: ItemState::Asking,
        fraction: 0.0,
        job: None,
        note: String::new(),
        warnings: Vec::new(),
        details: false,
        as_is: None,
    });
}

#[cfg(unix)]
fn click(h: &mut Harness<'static, App>, label: &str) {
    h.get_by_label(label).click();
    h.step();
    h.step();
}

#[cfg(unix)]
fn app_window(rig: &Rig) -> Harness<'static, App> {
    let mut h = harness(rig.app(&egui::Context::default()));
    h.run_steps(3);
    h
}

#[cfg(unix)]
#[test]
fn restart_now_with_a_job_asks_first_and_starts_nothing_until_the_job_is_gone() {
    let rig = Rig::new("restart-jobs");
    let dir = Scratch::new("gui-restart-jobs");
    let mut h = app_window(&rig);
    ready(&mut h, &dir, "exit 0");
    waiting_job(&mut h);
    click(&mut h, "Restart now");
    h.get_by_label("Cancel the jobs and restart");
    std::thread::sleep(Duration::from_millis(300));
    h.run_steps(3);
    assert!(matches!(h.state().updater.stage, Stage::Ready(_)) && started(&dir).is_empty());
    click(&mut h, "Keep waiting");
    assert!(!h.state().updater.restart_asked() && h.state().unfinished_jobs() == 1);
    assert!(started(&dir).is_empty());
    // (a quit asked for while this question stands takes its place: no restart after it)
    click(&mut h, "Restart now");
    let ctx = h.ctx.clone();
    h.state_mut().request_quit(&ctx);
    h.run_steps(3);
    assert!(h.state().quit.asking && !h.state().updater.restart_asked());
    click(&mut h, "Keep waiting");
    click(&mut h, "Restart now");
    h.get_by_label("Cancel the jobs and restart").click();
    assert!(frames_until(&mut h, |_, closed| closed), "not closed");
    assert_eq!(h.state().unfinished_jobs(), 0);
    assert_eq!(started(&dir), "--after-update\n", "started once");
    // nothing was left for the new program to find half done
    eframe::App::on_exit(h.state_mut(), None);
    assert!(!rig.dir.join("cfg/interrupted.toml").exists());
}

#[cfg(unix)]
#[test]
fn restart_now_without_jobs_starts_at_once_and_closes() {
    let rig = Rig::new("restart-idle");
    let dir = Scratch::new("gui-restart-idle");
    let mut h = app_window(&rig);
    ready(&mut h, &dir, "exit 0");
    click(&mut h, "Restart now");
    assert!(frames_until(&mut h, |_, closed| closed));
    assert_eq!(started(&dir), "--after-update\n");
}

/// A job added while the new program's start is watched: the window stays for it when asked to, and
/// goes when it ended - it is never cut off and the new program never gets it.
#[cfg(unix)]
#[test]
fn a_job_added_while_the_new_program_starts_keeps_this_window_until_it_ended() {
    let rig = Rig::new("restart-late-job");
    let dir = Scratch::new("gui-restart-late-job");
    let mut h = app_window(&rig);
    ready(&mut h, &dir, "exit 0");
    click(&mut h, "Restart now");
    waiting_job(&mut h);
    frames_until(&mut h, |a, _| a.updater.handed_over());
    h.run_steps(3);
    assert_eq!(h.state().unfinished_jobs(), 1);
    h.input_mut().viewports.get_mut(&egui::ViewportId::ROOT).unwrap().events.push(egui::ViewportEvent::Close);
    h.step();
    assert!(h.state().quit.asking, "closed over a job");
    h.input_mut().viewports.get_mut(&egui::ViewportId::ROOT).unwrap().events.clear();
    h.run_steps(2);
    click(&mut h, "Keep waiting");
    h.state_mut().queue[0].state = ItemState::Done;
    assert!(frames_until(&mut h, |_, closed| closed), "the old window stays for good");
}

/// A new program that fails: rolled back, this window goes on with its jobs - none is sent again.
#[cfg(unix)]
#[test]
fn a_failed_restart_keeps_the_window_and_its_queue_as_they_were() {
    let rig = Rig::new("restart-failed");
    let dir = Scratch::new("gui-restart-failed");
    let mut h = app_window(&rig);
    let target = ready(&mut h, &dir, "exit 3");
    click(&mut h, "Restart now");
    waiting_job(&mut h);
    frames_until(&mut h, |a, _| matches!(a.updater.stage, Stage::Failed(_)));
    assert_eq!(std::fs::read(&target).unwrap(), b"the old axross-printer");
    assert_eq!((h.state().queue.len(), h.state().unfinished_jobs()), (1, 1));
    assert!(!h.state().updater.handed_over());
}

#[cfg(unix)]
#[test]
fn restart_now_after_another_update_neither_rolls_back_nor_refuses() {
    let rig = Rig::new("restart-changed");
    let dir = Scratch::new("gui-restart-changed");
    let mut h = app_window(&rig);
    let target = ready(&mut h, &dir, "exit 0");
    std::fs::write(&target, b"v3 by another update").unwrap();
    click(&mut h, "Restart now");
    frames_until(&mut h, |a, _| matches!(a.updater.stage, Stage::Failed(_)));
    let Stage::Failed(why) = &h.state().updater.stage else { unreachable!() };
    assert!(why.contains("another copy"), "{why}");
    assert_eq!(std::fs::read(&target).unwrap(), b"v3 by another update");
    assert!(dir.join("axross-printer-gui.previous").exists());
    assert!(axross_printer_update::refused(&target).is_empty());
}
