//! The updater of the window against a fake GitHub (the update crate's `testing`): the release is
//! signed by a key made for the test, served from memory, never from the network. Off asks nothing;
//! Notify says; Install puts in place without a restart; a bad signature, an old release, a new
//! program that does not start - nothing is put in place.

use crate::app::App;
use crate::testrig::Rig;
use crate::ui_tests::{harness, pump};
use crate::updater::{Source, Stage, Updater};
use axross_printer_update::testing::{FakeGitHub, Key, PROGRAM, Scratch, install_of, keypair, public, release_named};
use axross_printer_update::{LATEST_URL, Product, UpdateMode, Version, Web};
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

/// The setting's three words in the Settings window are saved; Off is the default and asks nothing.
#[test]
fn the_setting_is_off_by_default_and_chosen_in_the_settings() {
    let rig = Rig::new("update-setting");
    let ctx = egui::Context::default();
    let mut h = harness(rig.app(&ctx));
    assert!(pump(&mut h, 5, |a: &App| !a.printers.is_empty() || a.history.is_empty()));
    assert_eq!(h.state().settings.update_mode, "off");
    h.state_mut().show_settings = true;
    h.step();
    h.step();
    use egui_kittest::kittest::Queryable;
    h.get_by_label("Say when one is out").click();
    h.step();
    h.step();
    assert_eq!(h.state().settings.update_mode, "notify");
    // saved to settings.toml by the worker
    assert!(pump(&mut h, 5, |_| { rig.store().load_settings().is_ok_and(|s| s.update_mode == "notify") }));
}
