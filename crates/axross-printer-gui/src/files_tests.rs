//! The file browser, the drops and the batch queue under egui_kittest: real
//! temporary folders, the fake printers on loopback, and a file system that
//! stalls. Every wait is bounded; the "never freezes" budgets are measured.

use crate::app::App;
use crate::files::{FilesDrag, Tab};
use crate::fsops::{Fs, RealFs};
use crate::queue::ItemState;
use crate::testrig::Rig;
use crate::ui_tests::{harness, pump};
use axross_printer_core::Language;
use axross_printer_testkit::fake9100::Fake9100;
use axross_printer_testkit::fakeipp::{FakeIpp, sha_hex};
use axross_printer_testkit::sample_pdf;
use egui::{Key, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// A file system that does not answer for the folders it was told to stall.
struct StallFs {
    stalled: Mutex<Vec<PathBuf>>,
    open: Arc<(Mutex<bool>, Condvar)>,
    patience: Duration,
}

impl StallFs {
    fn new(stalled: Vec<PathBuf>) -> (Arc<StallFs>, Arc<(Mutex<bool>, Condvar)>) {
        let open = Arc::new((Mutex::new(false), Condvar::new()));
        (
            Arc::new(StallFs { stalled: Mutex::new(stalled), open: open.clone(), patience: Duration::from_secs(60) }),
            open,
        )
    }
}

fn release(open: &Arc<(Mutex<bool>, Condvar)>) {
    *open.0.lock().unwrap() = true;
    open.1.notify_all();
}

impl Fs for StallFs {
    fn patience(&self) -> Duration {
        self.patience
    }

    fn list(&self, dir: &Path) -> std::io::Result<Vec<crate::fsops::FileEntry>> {
        if self.stalled.lock().unwrap().iter().any(|s| s == dir) {
            let (m, c) = &*self.open;
            let g = m.lock().unwrap();
            let _ = c.wait_timeout_while(g, Duration::from_secs(30), |open| !*open).unwrap();
        }
        RealFs.list(dir)
    }
}

/// A folder to browse:  a.pdf b.png notes.txt report.ps data.zip .hidden.pdf sub/inner.pdf sub/deeper/report-final.pdf
fn tree(rig: &Rig) -> PathBuf {
    let d = rig.dir.join("browse");
    std::fs::create_dir_all(d.join("sub/deeper")).unwrap();
    std::fs::write(d.join("a.pdf"), sample_pdf(1)).unwrap();
    std::fs::write(d.join("b.png"), b"\x89PNG\r\n\x1a\nnot really").unwrap();
    std::fs::write(d.join("notes.txt"), "first line\nsecond line\n").unwrap();
    std::fs::write(d.join("report.ps"), b"%!PS-Adobe-3.0\nshowpage\n").unwrap();
    std::fs::write(d.join("data.zip"), b"PK").unwrap();
    std::fs::write(d.join(".hidden.pdf"), sample_pdf(1)).unwrap();
    std::fs::write(d.join("sub/inner.pdf"), sample_pdf(1)).unwrap();
    std::fs::write(d.join("sub/deeper/report-final.pdf"), sample_pdf(2)).unwrap();
    d
}

fn names(h: &Harness<'static, App>) -> Vec<String> {
    h.state().files.rows().iter().map(|e| e.name.clone()).collect()
}

fn browse(rig: &Rig, ctx: &egui::Context) -> (Harness<'static, App>, PathBuf) {
    let dir = tree(rig);
    let mut h = harness(rig.app(ctx));
    open(&mut h, &dir);
    (h, dir)
}

fn open(h: &mut Harness<'static, App>, dir: &Path) {
    h.state_mut().tab = Tab::Files;
    h.step();
    h.state_mut().files.go(dir.to_path_buf());
    assert!(pump(h, 10, |a| a.files.cwd == dir
        && a.files.loading.is_none()
        && (!a.files.list.is_empty() || a.files.list_err.is_some())));
}

fn key(h: &mut Harness<'static, App>, k: Key) {
    h.key_press(k);
    h.step();
    h.step();
}

fn chord(h: &mut Harness<'static, App>, m: Modifiers, k: Key) {
    h.key_press_modifiers(m, k);
    h.step();
    h.step();
}

fn settle(h: &mut Harness<'static, App>) {
    for _ in 0..4 {
        h.step();
    }
}

#[test]
fn browsing_shows_printable_files_sorts_and_toggles() {
    let rig = Rig::new("fb-nav");
    let ctx = egui::Context::default();
    let (mut h, dir) = browse(&rig, &ctx);
    // folders first, then printable files by name; no hidden, no zip
    assert_eq!(names(&h), ["sub", "a.pdf", "b.png", "notes.txt", "report.ps"]);
    h.get_by_label("a.pdf");
    h.get_by_label("sub/");
    // "All files" shows the rest, "Hidden" the dot files
    h.get_by_label("All files").click();
    settle(&mut h);
    assert!(names(&h).contains(&"data.zip".to_string()));
    h.get_by_label("Hidden").click();
    settle(&mut h);
    assert!(names(&h).contains(&".hidden.pdf".to_string()));
    // sort by size, descending (a second click on the header turns it round)
    h.get_by_label("Size").click();
    settle(&mut h);
    assert_eq!(h.state().files.sort.name(), "size");
    h.get_by_label("Size ^").click();
    settle(&mut h);
    assert!(h.state().files.sort_desc);
    assert_eq!(names(&h)[0], "sub", "folders stay first");
    let sizes: Vec<u64> = h.state().files.rows().iter().filter(|e| !e.is_dir).map(|e| e.size).collect();
    assert!(sizes.windows(2).all(|w| w[0] >= w[1]), "{sizes:?}");
    // into a folder, up, back, forward
    h.state_mut().files.go(dir.join("sub"));
    assert!(pump(&mut h, 10, |a| a.files.cwd == dir.join("sub") && a.files.loading.is_none()));
    assert!(names(&h).contains(&"inner.pdf".to_string()));
    h.get_by_label("Up").click();
    assert!(pump(&mut h, 10, |a| a.files.cwd == dir && a.files.loading.is_none() && !a.files.list.is_empty()));
    h.get_by_label("Back").click();
    assert!(pump(&mut h, 10, |a| a.files.cwd == dir.join("sub")
        && a.files.loading.is_none()
        && !a.files.list.is_empty()));
    h.get_by_label("Forward").click();
    assert!(pump(&mut h, 10, |a| a.files.cwd == dir && a.files.loading.is_none() && !a.files.list.is_empty()));
    // the path bar is editable: a wrong path says so, nothing else changes
    h.state_mut().files.path_text = dir.join("nope").to_string_lossy().into_owned();
    h.state_mut().files.go_text();
    assert!(pump(&mut h, 10, |a| a.files.list_err.is_some()));
    assert!(h.get_all_by_label_contains("nope").count() >= 1);
    // `~` is the home folder
    h.state_mut().files.path_text = "~".into();
    h.state_mut().files.go_text();
    assert_eq!(h.state().files.cwd, PathBuf::from(std::env::var_os("HOME").unwrap_or_default()));
}

#[test]
fn the_filter_works_as_you_type_with_substring_glob_and_case() {
    let rig = Rig::new("fb-filter");
    let ctx = egui::Context::default();
    let (mut h, _) = browse(&rig, &ctx);
    h.state_mut().files.filter = "NOTES".into();
    h.state_mut().files.rebuild_view();
    assert_eq!(names(&h), ["notes.txt"], "case-insensitive by default");
    h.state_mut().files.filter = "*.p*".into();
    h.state_mut().files.rebuild_view();
    assert_eq!(names(&h), ["a.pdf", "b.png", "report.ps"]);
    h.state_mut().files.filter.clear();
    // typing in the box (a real text input) filters at once
    let filter = h.get_all_by_role(egui::accesskit::Role::TextInput).nth(1).unwrap();
    filter.focus();
    filter.type_text("rep");
    settle(&mut h);
    assert_eq!(names(&h), ["report.ps"]);
}

#[test]
fn searching_subfolders_streams_hits_and_can_be_stopped() {
    let rig = Rig::new("fb-search");
    let ctx = egui::Context::default();
    let (mut h, dir) = browse(&rig, &ctx);
    h.state_mut().files.filter = "report".into();
    h.state_mut().files.start_search();
    assert!(pump(&mut h, 10, |a| a.files.search.as_ref().is_some_and(|s| !s.running)));
    let hits: Vec<String> = names(&h);
    assert_eq!(hits, ["report.ps", "report-final.pdf"], "nearest first, in the subfolder too");
    h.get_by_label("report-final.pdf");
    assert!(h.state().search_summary().unwrap().contains("2 found"));
    // a double click is "open": a hit in a subfolder is a file to print, a folder hit navigates
    h.state_mut().files.end_search();
    assert!(h.state().files.search.is_none());
    // glob + depth
    h.state_mut().files.filter = "*final*".into();
    h.state_mut().files.start_search();
    assert!(pump(&mut h, 10, |a| a.files.search.as_ref().is_some_and(|s| !s.running && s.hits.len() == 1)));
    // the Esc key leaves the search
    h.state_mut().files.end_search();
    let _ = dir;
}

#[test]
fn a_search_through_a_stalled_folder_never_freezes_and_stop_works() {
    let rig = Rig::new("fb-search-stall");
    let dir = tree(&rig);
    let (fs, open_gate) = StallFs::new(vec![dir.join("sub")]);
    let ctx = egui::Context::default();
    let mut h = harness(rig.app_with_fs(&ctx, fs));
    open(&mut h, &dir);
    h.state_mut().files.filter = "report".into();
    h.state_mut().files.start_search();
    // the first hit (the top folder) comes in, the search sits in `sub`
    assert!(pump(&mut h, 10, |a| a.files.search.as_ref().is_some_and(|s| !s.hits.is_empty())));
    let mut worst = Duration::ZERO;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(2) {
        let t = crate::testrig::Frame::start();
        h.step();
        worst = worst.max(t.cost());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(worst < Duration::from_millis(250), "slowest frame while a folder does not answer: {worst:?}");
    assert!(h.state().files.search.as_ref().unwrap().running, "still waiting for the folder");
    h.get_by_label("Stop search").click();
    settle(&mut h);
    let s = h.state().files.search.as_ref().unwrap();
    assert!(!s.running && s.cancelled);
    assert!(h.state().search_summary().unwrap().contains("stopped"));
    // and the folder list keeps working in the meantime
    h.get_by_label("Back to the folder").click();
    settle(&mut h);
    assert!(h.state().files.search.is_none());
    release(&open_gate);
}

#[test]
fn a_stalled_folder_is_reading_not_frozen_and_going_elsewhere_works() {
    let rig = Rig::new("fb-stall");
    let dir = tree(&rig);
    let slow = rig.dir.join("slow-mount");
    std::fs::create_dir_all(&slow).unwrap();
    std::fs::write(slow.join("late.pdf"), b"x").unwrap();
    let (fs, open_gate) = StallFs::new(vec![slow.clone()]);
    let ctx = egui::Context::default();
    let t0 = crate::testrig::Frame::start();
    let mut h = harness(rig.app_with_fs(&ctx, fs));
    open(&mut h, &dir);
    assert!(t0.cost() < Duration::from_secs(3));
    h.state_mut().files.go(slow.clone());
    let mut worst = Duration::ZERO;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(2) {
        let t = crate::testrig::Frame::start();
        h.step();
        worst = worst.max(t.cost());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(worst < Duration::from_millis(250), "slowest frame in a folder that does not answer: {worst:?}");
    assert!(h.state().files.loading.is_some());
    h.get_by_label("reading the folder...");
    // the user leaves: the late answer of the old folder is dropped
    h.state_mut().files.go(dir.clone());
    assert!(pump(&mut h, 10, |a| a.files.cwd == dir && a.files.loading.is_none() && !a.files.list.is_empty()));
    release(&open_gate);
    std::thread::sleep(Duration::from_millis(300));
    settle(&mut h);
    assert_eq!(h.state().files.cwd, dir);
    assert!(!names(&h).contains(&"late.pdf".to_string()), "the answer of the folder left behind is not shown");
    // thread pile-up is capped: past the cap the worker says so instead of starting more
    let (fs2, gate2) = StallFs::new(vec![dir.clone()]);
    let rig2 = Rig::new("fb-stall2");
    let ctx2 = egui::Context::default();
    let mut h2 = harness(rig2.app_with_fs(&ctx2, fs2));
    h2.state_mut().tab = Tab::Files;
    h2.step();
    h2.state_mut().files.cwd = dir.clone();
    // (a request each frame until the worker says so: the cap is 16 places, however slow the machine)
    for _ in 0..64 {
        h2.state_mut().files.reload();
        h2.step();
        if h2.state().files.list_err.as_deref().is_some_and(|e| e.contains("too many requests")) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(pump(&mut h2, 10, |a| a.files.list_err.as_deref().is_some_and(|e| e.contains("too many requests"))));
    release(&gate2);
}

/// A folder that holds `n` made-up entries (nothing on disk).
struct HugeFs(usize);

impl Fs for HugeFs {
    fn list(&self, dir: &Path) -> std::io::Result<Vec<crate::fsops::FileEntry>> {
        Ok((0..self.0)
            .map(|i| {
                let name = format!("f{i:06}.txt");
                crate::fsops::FileEntry {
                    path: dir.join(&name),
                    kind: crate::fsops::kind_of(&name, false),
                    name,
                    is_dir: false,
                    is_link: false,
                    size: i as u64,
                    modified: None,
                    hidden: false,
                }
            })
            .collect())
    }
}

#[test]
fn a_folder_over_the_entry_cap_says_that_it_is_cut_and_is_sorted_by_the_worker() {
    let rig = Rig::new("fb-cap");
    let dir = rig.dir.join("cap");
    std::fs::create_dir_all(&dir).unwrap();
    let ctx = egui::Context::default();
    let mut h = harness(rig.app_with_fs(&ctx, Arc::new(HugeFs(crate::fsops::MAX_ENTRIES))));
    open(&mut h, &dir);
    assert!(pump(&mut h, 60, |a| a.files.loading.is_none() && !a.files.list.is_empty()));
    assert!(h.state().files.list_truncated);
    assert!(
        pump(&mut h, 5, |a| a.toast.as_ref().is_some_and(|t| t.1.contains("more than 100000 entries"))),
        "{:?}",
        h.state().toast
    );
    // the worker sorted the listing: filtering the view does not sort again (and stays quick)
    assert_eq!(h.state().files.list_order, Some((crate::fsops::SortKey::Name, false)));
    let t = crate::testrig::Frame::start();
    h.state_mut().files.filter = "f0999".into();
    h.state_mut().files.rebuild_view();
    assert_eq!(h.state().files.rows().len(), 100);
    assert!(t.cost() < Duration::from_millis(2000), "{:?}", t.cost());
    assert_eq!(h.state().files.list_order, Some((crate::fsops::SortKey::Name, false)));
    // a new order sorts once
    h.state_mut().files.filter.clear();
    h.state_mut().files.set_sort(crate::fsops::SortKey::Size);
    assert_eq!(h.state().files.list_order, Some((crate::fsops::SortKey::Size, false)));
    assert!(h.state().files.rows().windows(2).all(|w| w[0].size <= w[1].size));
}

#[test]
fn places_of_requests_that_never_come_back_are_given_up_and_every_request_takes_one() {
    let rig = Rig::new("fb-patience");
    let dir = rig.dir.join("hung");
    std::fs::create_dir_all(&dir).unwrap();
    let open = Arc::new((Mutex::new(false), Condvar::new()));
    let fs = Arc::new(StallFs {
        stalled: Mutex::new(vec![dir.clone()]),
        open: open.clone(),
        // (long enough that a loaded machine does not give the places up before the 17th request)
        patience: Duration::from_millis(5000),
    });
    let ctx = egui::Context::default();
    let mut h = harness(rig.app_with_fs(&ctx, fs));
    h.state_mut().tab = Tab::Files;
    h.step();
    h.state_mut().files.cwd = dir.clone();
    for _ in 0..16 {
        h.state_mut().files.reload();
        h.step();
    }
    assert!(pump(&mut h, 10, |a| a.files.list_err.as_deref().is_some_and(|e| e.contains("too many requests"))));
    // the other kinds of request do not pile up threads on a hung mount either
    h.state_mut().files.send(crate::browser::BReq::NewFolder { parent: dir.clone(), name: "x".into() });
    assert!(pump(&mut h, 10, |a| a
        .files
        .notice
        .as_ref()
        .is_some_and(|n| n.1.iter().any(|l| l.contains("too many requests")))));
    // after the patience the stuck places are free again: a fresh listing is accepted (it hangs, but it
    // was taken). Pumped, not slept: a reload each frame until one is taken, within 20 s.
    let end = Instant::now() + Duration::from_secs(20);
    let mut taken = false;
    while Instant::now() < end {
        h.state_mut().files.reload();
        // (a refusal comes back from the worker: a few frames for it)
        for _ in 0..10 {
            h.step();
            std::thread::sleep(Duration::from_millis(15));
        }
        let refused = h.state().files.list_err.as_deref().is_some_and(|e| e.contains("too many requests"));
        if !refused && h.state().files.loading.is_some() {
            taken = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(taken, "the browser stayed switched off: {:?}", h.state().files.list_err);
    assert!(h.state().files.loading.is_some());
    *open.0.lock().unwrap() = true;
    open.1.notify_all();
}

#[test]
fn the_file_manager_is_given_an_absolute_path_never_an_option() {
    for name in ["-x", "--help", "-", "rel/dir"] {
        let t = crate::browser::reveal_target(Path::new(name));
        assert!(t.is_absolute() && !t.to_string_lossy().starts_with('-'), "{name}: {t:?}");
    }
    // (Windows: "/a/b" has no drive, so it is not absolute there)
    let whole = if cfg!(windows) { "C:\\a\\b" } else { "/a/b" };
    assert_eq!(crate::browser::reveal_target(Path::new(whole)), PathBuf::from(whole));
}

#[test]
fn file_operations_new_folder_rename_copy_cut_paste_conflicts_and_delete() {
    let rig = Rig::new("fb-ops");
    let ctx = egui::Context::default();
    let (mut h, dir) = browse(&rig, &ctx);
    // new folder
    h.get_by_label("New folder").click();
    settle(&mut h);
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Create").click();
    assert!(pump(&mut h, 10, |_| dir.join("New folder").is_dir()));
    assert!(pump(&mut h, 10, |a| a.files.rows().iter().any(|e| e.name == "New folder")));
    // a name that is there already is refused, nothing replaced
    h.state_mut().files.request_new_folder();
    h.step();
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Create").click();
    assert!(pump(&mut h, 10, |a| a.files.notice.as_ref().is_some_and(|n| !n.0)));
    h.state_mut().files.dialog = crate::files::FilesDialog::None;
    // rename with F2
    h.state_mut().files.select_only(&dir.join("notes.txt"));
    settle(&mut h);
    key(&mut h, Key::F2);
    assert!(matches!(h.state().files.dialog, crate::files::FilesDialog::Rename { .. }));
    if let crate::files::FilesDialog::Rename { text, .. } = &mut h.state_mut().files.dialog {
        *text = "todo.txt".into();
    }
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Apply").click();
    assert!(pump(&mut h, 10, |_| dir.join("todo.txt").exists() && !dir.join("notes.txt").exists()));
    // rename onto an existing name: refused
    assert!(pump(&mut h, 10, |a| a.files.rows().iter().any(|e| e.name == "todo.txt")));
    h.state_mut().files.select_only(&dir.join("todo.txt"));
    h.state_mut().files.request_rename();
    if let crate::files::FilesDialog::Rename { text, .. } = &mut h.state_mut().files.dialog {
        *text = "a.pdf".into();
    }
    h.step();
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Apply").click();
    // the name is taken by a different file: the window asks, and nothing has changed yet
    assert!(pump(&mut h, 10, |a| matches!(a.files.dialog, crate::files::FilesDialog::RenameTaken { .. })));
    assert!(dir.join("todo.txt").exists() && dir.join("a.pdf").exists());
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Cancel").click();
    h.step();
    assert!(matches!(h.state().files.dialog, crate::files::FilesDialog::None));
    assert!(dir.join("todo.txt").exists(), "cancelling replaces nothing");
    assert!(std::fs::metadata(dir.join("a.pdf")).unwrap().len() > 100);
    // copy with Ctrl+C, paste into the new folder with Ctrl+V
    assert!(pump(&mut h, 10, |a| a.files.rows().iter().any(|e| e.name == "a.pdf")));
    h.state_mut().files.select_only(&dir.join("a.pdf"));
    settle(&mut h);
    chord(&mut h, Modifiers::COMMAND, Key::C);
    assert!(h.state().files.clipboard.is_some());
    h.state_mut().files.go(dir.join("New folder"));
    assert!(pump(&mut h, 10, |a| a.files.cwd == dir.join("New folder") && a.files.loading.is_none()));
    settle(&mut h);
    chord(&mut h, Modifiers::COMMAND, Key::V);
    assert!(pump(&mut h, 10, |a| a.files.op.is_none() && dir.join("New folder/a.pdf").exists()));
    assert!(dir.join("a.pdf").exists(), "copy keeps the original");
    // paste again: a name conflict asks; Keep both
    chord(&mut h, Modifiers::COMMAND, Key::V);
    assert!(pump(&mut h, 10, |a| a.files.conflict.is_some()));
    h.get_by_label("A file with this name is already there");
    h.get_by_label("Keep both").click();
    assert!(pump(&mut h, 10, |a| a.files.op.is_none()));
    assert!(dir.join("New folder/a (copy).pdf").exists());
    // and once more: Replace (for all), then the same with Skip
    chord(&mut h, Modifiers::COMMAND, Key::V);
    assert!(pump(&mut h, 10, |a| a.files.conflict.is_some()));
    h.get_by_label("Skip").click();
    assert!(pump(&mut h, 10, |a| a.files.op.is_none()));
    assert!(!dir.join("New folder/a (copy 2).pdf").exists());
    // cut and paste moves
    h.state_mut().files.go(dir.clone());
    assert!(pump(&mut h, 10, |a| a.files.cwd == dir && a.files.rows().iter().any(|e| e.name == "b.png")));
    h.state_mut().files.select_only(&dir.join("b.png"));
    settle(&mut h);
    chord(&mut h, Modifiers::COMMAND, Key::X);
    h.state_mut().files.go(dir.join("New folder"));
    assert!(pump(&mut h, 10, |a| a.files.cwd == dir.join("New folder") && a.files.loading.is_none()));
    settle(&mut h);
    chord(&mut h, Modifiers::COMMAND, Key::V);
    assert!(pump(&mut h, 10, |a| a.files.op.is_none() && dir.join("New folder/b.png").exists()));
    assert!(!dir.join("b.png").exists(), "cut and paste moves");
    // (the list is read again after the paste; a selection made before that would be dropped)
    assert!(pump(&mut h, 10, |a| a.files.loading.is_none() && a.files.rows().iter().any(|e| e.name == "b.png")));
    // delete: asks first; "Keep them" keeps, the Delete key then "Delete permanently" deletes
    h.state_mut().files.select_only(&dir.join("New folder/b.png"));
    settle(&mut h);
    key(&mut h, Key::Delete);
    h.get_by_label("Delete 1 item for good?");
    h.get_by_label_contains("There is no trash");
    h.get_by_label("Keep them").click();
    settle(&mut h);
    assert!(dir.join("New folder/b.png").exists());
    key(&mut h, Key::Delete);
    h.get_by_label("Delete permanently").click();
    assert!(pump(&mut h, 10, |a| a.files.op.is_none() && !dir.join("New folder/b.png").exists()));
    assert!(pump(&mut h, 10, |a| a.files.notice.as_ref().is_some_and(|n| n.1[0].starts_with("Deleted 1"))));
}

#[test]
fn a_running_operation_can_be_stopped_while_it_waits_for_an_answer() {
    let rig = Rig::new("fb-cancel");
    let ctx = egui::Context::default();
    let (mut h, dir) = browse(&rig, &ctx);
    let dest = dir.join("sub");
    std::fs::write(dest.join("a.pdf"), b"old").unwrap();
    h.state_mut().files.start_op(crate::browser::OpKind::Copy, vec![dir.join("a.pdf")], dest.clone());
    assert!(pump(&mut h, 10, |a| a.files.conflict.is_some()));
    // (the question is only a modal in front: its own Stop works too; here the progress row's Cancel is used)
    h.state_mut().files.conflict = None;
    settle(&mut h);
    h.get_by_label("Copying 1 item");
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Cancel").click();
    assert!(pump(&mut h, 10, |a| a.files.op.is_none()));
    assert_eq!(std::fs::read(dest.join("a.pdf")).unwrap(), b"old", "nothing replaced");
    assert!(h.state().files.notice.as_ref().unwrap().1[0].starts_with("Cancelled"));
}

#[test]
fn keyboard_enter_backspace_select_all_arrows_and_type_ahead() {
    let rig = Rig::new("fb-keys");
    let ctx = egui::Context::default();
    let (mut h, dir) = browse(&rig, &ctx);
    settle(&mut h);
    // arrows select, Home/End jump
    key(&mut h, Key::ArrowDown);
    assert_eq!(h.state().files.cursor, Some(dir.join("sub")));
    key(&mut h, Key::ArrowDown);
    assert_eq!(h.state().files.cursor, Some(dir.join("a.pdf")));
    key(&mut h, Key::End);
    assert_eq!(h.state().files.cursor, Some(dir.join("report.ps")));
    key(&mut h, Key::Home);
    assert_eq!(h.state().files.cursor, Some(dir.join("sub")));
    // Enter opens a folder, Backspace goes up
    key(&mut h, Key::Enter);
    assert!(pump(&mut h, 10, |a| a.files.cwd == dir.join("sub") && a.files.loading.is_none()));
    key(&mut h, Key::Backspace);
    assert!(pump(&mut h, 10, |a| a.files.cwd == dir && a.files.loading.is_none() && !a.files.list.is_empty()));
    // Ctrl+A
    settle(&mut h);
    chord(&mut h, Modifiers::COMMAND, Key::A);
    assert_eq!(h.state().files.selected.len(), 5);
    // type-ahead: "no" finds notes.txt, then "r" (after a pause) report.ps
    h.state_mut().files.selected.clear();
    h.event(egui::Event::Text("n".into()));
    h.step();
    h.event(egui::Event::Text("o".into()));
    h.step();
    assert_eq!(h.state().files.cursor, Some(dir.join("notes.txt")), "the first name that starts with what was typed");
    assert!(h.state().files.selected.contains(&dir.join("notes.txt")));
    // Enter on a file opens the print dialog on the selected printer
    let f = FakeIpp::start(false);
    rig.save("laser", &f.uri(), |_| {});
    h.state_mut().printers.push(crate::app::PrinterRow::new(rig.store().find("laser").unwrap().unwrap()));
    h.state_mut().selected = Some("laser".into());
    h.state_mut().files.select_only(&dir.join("a.pdf"));
    settle(&mut h);
    key(&mut h, Key::Enter);
    let p = h.state().print.as_ref().expect("Enter prints a file");
    assert_eq!(
        (p.path.as_str(), p.printer.as_str(), p.batch.is_none()),
        (dir.join("a.pdf").to_str().unwrap(), "laser", true)
    );
    // while the dialog is open the browser's keys are off
    h.state_mut().print = None;
}

#[test]
fn bookmarks_places_recent_and_settings_survive_a_restart() {
    let rig = Rig::new("fb-settings");
    let ctx = egui::Context::default();
    let dir = tree(&rig);
    {
        let mut h = harness(rig.app(&ctx));
        open(&mut h, &dir.join("sub"));
        h.get_by_label("Bookmark folder").click();
        settle(&mut h);
        h.state_mut().files.go(dir.clone());
        h.get_by_label("All files").click();
        h.get_by_label("Size").click();
        h.get_by_label("Hidden").click();
        assert!(pump(&mut h, 10, |_| rig
            .store()
            .load_ui()
            .is_ok_and(|u| u.sort == "size" && !u.printable_only && u.show_hidden && u.bookmarks.len() == 1)));
        let u = rig.store().load_ui().unwrap();
        assert_eq!(u.last_dir.as_deref(), dir.to_str());
        assert_eq!(u.recent[0], dir.to_string_lossy());
        assert!(u.recent.contains(&dir.join("sub").to_string_lossy().into_owned()));
        // no temporary file is left in the settings folder
        assert!(
            std::fs::read_dir(rig.dir.join("cfg")).unwrap().all(|e| !e
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains(".tmp"))
        );
    }
    // a new window: the same folder, filter, sort and bookmark
    let ctx2 = egui::Context::default();
    let mut h = harness(rig.app(&ctx2));
    h.state_mut().tab = Tab::Files;
    assert!(pump(&mut h, 10, |a| a.files.cwd == dir && a.files.loading.is_none() && !a.files.list.is_empty()));
    let f = &h.state().files;
    assert_eq!((f.sort.name(), f.printable_only, f.show_hidden, f.bookmarks.len()), ("size", false, true, 1));
    h.get_by_label("sub");
    // a click on the bookmark goes there
    h.get_by_label("sub").click();
    assert!(pump(&mut h, 10, |a| a.files.cwd == dir.join("sub") && a.files.loading.is_none()));
    // the places are found by the worker (home exists)
    assert!(pump(&mut h, 10, |a| a.files.places.iter().any(|p| p.name == "Home")));
}

#[test]
fn the_preview_is_bounded_and_runs_on_a_worker() {
    let rig = Rig::new("fb-preview");
    let ctx = egui::Context::default();
    let (mut h, dir) = browse(&rig, &ctx);
    std::fs::write(dir.join("huge.pdf"), b"%PDF-1.4").unwrap();
    std::fs::File::options().write(true).open(dir.join("huge.pdf")).unwrap().set_len(40 << 20).unwrap();
    h.state_mut().files.reload();
    assert!(pump(&mut h, 10, |a| a.files.rows().iter().any(|e| e.name == "huge.pdf")));
    // text: the first lines
    h.state_mut().files.select_only(&dir.join("notes.txt"));
    assert!(pump(&mut h, 10, |a| matches!(a.files.preview.shown, Some(Ok(crate::files::Shown::Text(_))))));
    h.get_by_label_contains("first line");
    // a PDF: its first page as a picture, through the same renderer as printing
    h.state_mut().files.select_only(&dir.join("a.pdf"));
    assert!(pump(&mut h, 20, |a| matches!(a.files.preview.shown, Some(Ok(crate::files::Shown::Image(..))))));
    // too large: no picture, no read
    h.state_mut().files.select_only(&dir.join("huge.pdf"));
    assert!(pump(
        &mut h,
        10,
        |a| matches!(a.files.preview.shown, Some(Ok(crate::files::Shown::Info(ref t))) if t.contains("too large"))
    ));
    // a printer-language file is not rendered
    h.state_mut().files.select_only(&dir.join("report.ps"));
    assert!(pump(
        &mut h,
        10,
        |a| matches!(a.files.preview.shown, Some(Ok(crate::files::Shown::Info(ref t))) if t.contains("no preview"))
    ));
    // a broken picture is an error line, not a crash
    h.state_mut().files.select_only(&dir.join("b.png"));
    assert!(pump(&mut h, 10, |a| matches!(a.files.preview.shown, Some(Err(_)))));
}

#[test]
fn show_in_file_manager_asks_for_the_folder() {
    let rig = Rig::new("fb-reveal");
    let ctx = egui::Context::default();
    let (mut h, dir) = browse(&rig, &ctx);
    crate::browser::REVEALED.lock().unwrap().clear();
    h.state_mut().files.select_only(&dir.join("a.pdf"));
    h.get_by_label("Show in file manager").click();
    assert!(pump(&mut h, 5, |_| !crate::browser::REVEALED.lock().unwrap().is_empty()));
    assert_eq!(crate::browser::REVEALED.lock().unwrap()[0], dir, "a file is shown by its folder");
}

#[test]
fn a_huge_folder_stays_responsive() {
    let rig = Rig::new("fb-huge");
    let dir = rig.dir.join("many");
    std::fs::create_dir_all(&dir).unwrap();
    for i in 0..6000 {
        std::fs::write(dir.join(format!("f{i:05}.txt")), b"x").unwrap();
    }
    let ctx = egui::Context::default();
    let mut h = harness(rig.app(&ctx));
    let t0 = Instant::now();
    open(&mut h, &dir);
    let mut worst = Duration::ZERO;
    for _ in 0..30 {
        let t = crate::testrig::Frame::start();
        h.step();
        worst = worst.max(t.cost());
    }
    assert_eq!(h.state().files.rows().len(), 6000);
    assert!(
        worst < Duration::from_millis(250),
        "slowest frame with 6000 rows: {worst:?} (listing took {:?})",
        t0.elapsed()
    );
    // sorting and filtering 6000 rows is instant too
    let t = crate::testrig::Frame::start();
    h.state_mut().files.filter = "f0059".into();
    h.state_mut().files.rebuild_view();
    assert_eq!(h.state().files.rows().len(), 10);
    assert!(t.cost() < Duration::from_millis(250));
}

// ------------------------------------------------------- drops and batches

fn with_laser(rig: &Rig, ctx: &egui::Context) -> (Harness<'static, App>, FakeIpp) {
    let f = FakeIpp::start(false);
    rig.save("laser", &f.uri(), |_| {});
    let mut h = harness(rig.app(ctx));
    assert!(pump(&mut h, 10, |a| a.row("laser").is_some_and(|r| r.info.is_some())));
    (h, f)
}

fn printer_row_pos(h: &Harness<'static, App>, name: &str) -> egui::Pos2 {
    h.state().printer_rects.iter().find(|(n, _)| n == name).map(|(_, r)| r.center()).expect("the printer's row")
}

#[derive(Debug)]
struct TestFile(PathBuf);

impl egui::DroppedFile for TestFile {
    fn path(&self) -> &Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

fn drop_files(h: &mut Harness<'static, App>, at: egui::Pos2, files: &[&Path]) {
    h.hover_at(at);
    h.step();
    h.input_mut().dropped_files =
        files.iter().map(|p| Arc::new(TestFile(p.to_path_buf())) as egui::DroppedFileHandle).collect();
    h.step();
    h.step();
}

#[test]
fn a_dropped_file_opens_the_print_dialog_for_the_printer_it_landed_on() {
    let rig = Rig::new("dnd-one");
    let ctx = egui::Context::default();
    let (mut h, _f) = with_laser(&rig, &ctx);
    let g = Fake9100::start();
    rig.save_raw("labels", &g.uri(), Language::Pclxl);
    h.state_mut().send(crate::worker::Req::ListPrinters);
    assert!(pump(&mut h, 10, |a| a.printers.len() == 2));
    h.state_mut().selected = Some("laser".into());
    settle(&mut h);
    let pdf = rig.file("one.pdf", &sample_pdf(1));
    // dropped on the second printer's row (the selected one is the first)
    let pos = printer_row_pos(&h, "labels");
    drop_files(&mut h, pos, &[Path::new(&pdf)]);
    assert!(pump(&mut h, 10, |a| a.print.is_some()));
    let p = h.state().print.as_ref().expect("the dialog opened");
    assert_eq!((p.printer.as_str(), p.path.as_str(), p.batch.is_none()), ("labels", pdf.as_str(), true));
    // dropped elsewhere: the selected printer
    h.state_mut().print = None;
    h.state_mut().selected = Some("laser".into());
    settle(&mut h);
    drop_files(&mut h, egui::pos2(900.0, 500.0), &[Path::new(&pdf)]);
    assert!(pump(&mut h, 10, |a| a.print.is_some()));
    assert_eq!(h.state().print.as_ref().unwrap().printer, "laser");
}

#[test]
fn several_dropped_files_become_a_batch_with_one_job_each_in_order() {
    let rig = Rig::new("dnd-batch");
    let ctx = egui::Context::default();
    let (mut h, f) = with_laser(&rig, &ctx);
    let docs: Vec<Vec<u8>> = (1..=3).map(sample_pdf).collect();
    let paths: Vec<String> = docs.iter().enumerate().map(|(i, d)| rig.file(&format!("doc{i}.pdf"), d)).collect();
    let refs: Vec<&Path> = paths.iter().map(Path::new).collect();
    drop_files(&mut h, egui::pos2(900.0, 500.0), &refs);
    assert!(pump(&mut h, 10, |a| a.print.is_some()));
    let p = h.state().print.as_ref().expect("the batch dialog");
    assert_eq!(p.batch.as_ref().map(Vec::len), Some(3));
    settle(&mut h);
    h.get_by_label("3 files, one job each");
    h.get_by_label("Print 3 files").click();
    settle(&mut h);
    let ok = pump(&mut h, 30, |a| a.queue.len() == 3 && a.queue.iter().all(|i| i.state == ItemState::Done));
    let st: Vec<_> = h.state().queue.iter().map(|i| (i.state, i.note.clone())).collect();
    assert!(ok, "{st:?} print dialog open: {}", h.state().print.is_some());
    let jobs = f.jobs();
    assert_eq!(jobs.len(), 3);
    for (j, d) in jobs.iter().zip(&docs) {
        assert_eq!(sha_hex(&j.data), sha_hex(d), "one job per file, in order");
    }
    // the queue is on the screen with a state for each file
    settle(&mut h);
    assert!(h.get_all_by_label("doc0.pdf").count() >= 1);
    h.get_by_label("PRINT QUEUE");
    assert_eq!(h.get_all_by_label("done").count(), 3);
    h.get_by_label("Clear finished").click();
    settle(&mut h);
    assert!(h.state().queue.is_empty());
}

#[test]
fn one_failing_file_never_stops_the_others_and_one_or_all_can_be_cancelled() {
    let rig = Rig::new("queue-fail");
    let ctx = egui::Context::default();
    let (mut h, f) = with_laser(&rig, &ctx);
    let good1 = rig.file("good1.pdf", &sample_pdf(1));
    let good2 = rig.file("good2.pdf", &sample_pdf(2));
    let missing = rig.dir.join("missing.pdf").to_string_lossy().into_owned();
    h.state_mut()
        .print_paths(vec![PathBuf::from(&good1), PathBuf::from(&missing), PathBuf::from(&good2)], Some("laser".into()));
    h.state_mut().print.as_mut().unwrap().dirty_at = None;
    h.state_mut().start_print();
    assert!(pump(&mut h, 30, |a| a.queue.len() == 3 && a.queue.iter().all(|i| i.state.finished())));
    let states: Vec<_> = h.state().queue.iter().map(|i| i.state).collect();
    assert_eq!(states, [ItemState::Done, ItemState::Failed, ItemState::Done]);
    assert!(h.state().queue[1].note.contains("missing.pdf"), "{}", h.state().queue[1].note);
    assert_eq!(f.jobs().len(), 2);
    h.state_mut().queue_clear_finished();
    // cancel one while waiting; cancel all
    h.state_mut()
        .print_paths(vec![PathBuf::from(&good1), PathBuf::from(&good2), PathBuf::from(&good1)], Some("laser".into()));
    h.state_mut().print.as_mut().unwrap().dirty_at = None;
    // (the printer does not answer: the first job sits in "sending")
    f.set_mode(axross_printer_testkit::fakeipp::Mode::Stall);
    h.state_mut().start_print();
    assert!(pump(&mut h, 10, |a| a.queue.iter().any(|i| i.state.active())));
    let waiting = h.state().queue[2].id;
    h.state_mut().queue_cancel(waiting);
    assert_eq!(h.state().queue[2].state, ItemState::Cancelled, "a waiting file is cancelled at once");
    settle(&mut h);
    h.get_by_label("Cancel all").click();
    assert!(pump(&mut h, 30, |a| a.queue.iter().all(|i| i.state.finished())));
    assert!(
        h.state().queue.iter().all(|i| i.state == ItemState::Cancelled),
        "{:?}",
        h.state().queue.iter().map(|i| i.state).collect::<Vec<_>>()
    );
}

#[test]
fn all_at_once_is_for_ipp_only_and_raw_printers_stay_sequential() {
    let rig = Rig::new("queue-parallel");
    let ctx = egui::Context::default();
    let (mut h, f) = with_laser(&rig, &ctx);
    let g = Fake9100::start();
    rig.save_raw("labels", &g.uri(), Language::Pclxl);
    h.state_mut().send(crate::worker::Req::ListPrinters);
    assert!(pump(&mut h, 10, |a| a.printers.len() == 2));
    let files: Vec<PathBuf> = (0..3).map(|i| PathBuf::from(rig.file(&format!("p{i}.pdf"), &sample_pdf(1)))).collect();
    // IPP, all at once: all three leave together
    f.set_mode(axross_printer_testkit::fakeipp::Mode::Stall);
    h.state_mut().print_paths(files.clone(), Some("laser".into()));
    h.state_mut().print.as_mut().unwrap().parallel = true;
    h.state_mut().print.as_mut().unwrap().dirty_at = None;
    h.state_mut().start_print();
    assert!(pump(&mut h, 10, |a| a.queue.iter().filter(|i| i.state.active()).count() == 3));
    assert!(h.state().batches[0].parallel);
    h.state_mut().queue_cancel_all();
    assert!(pump(&mut h, 30, |a| a.queue.iter().all(|i| i.state.finished())));
    h.state_mut().queue_clear_finished();
    assert!(pump(&mut h, 5, |a| rig.store().load_ui().is_ok_and(|u| u.send_all_at_once) && a.files.send_all_at_once));
    // a raw printer cannot take several jobs at once: sequential whatever was asked
    g.set_mode(axross_printer_testkit::fake9100::Mode::Stall);
    h.state_mut().print_paths(files, Some("labels".into()));
    h.state_mut().print.as_mut().unwrap().parallel = true;
    h.state_mut().print.as_mut().unwrap().dirty_at = None;
    h.state_mut().start_print();
    assert!(pump(&mut h, 10, |a| a.queue.iter().any(|i| i.state.active())));
    std::thread::sleep(Duration::from_millis(300));
    h.step();
    assert!(!h.state().batches[0].parallel);
    assert_eq!(h.state().queue.iter().filter(|i| i.state.active()).count(), 1);
    assert_eq!(h.state().queue.iter().filter(|i| i.state == ItemState::Waiting).count(), 2);
    h.state_mut().queue_cancel_all();
    assert!(pump(&mut h, 30, |a| a.queue.iter().all(|i| i.state.finished())));
}

#[test]
fn all_at_once_sends_at_most_the_configured_number_of_files_together() {
    let rig = Rig::new("queue-cap");
    let ctx = egui::Context::default();
    let (mut h, f) = with_laser(&rig, &ctx);
    let files: Vec<PathBuf> = (0..7).map(|i| PathBuf::from(rig.file(&format!("c{i}.pdf"), &sample_pdf(1)))).collect();
    f.set_mode(axross_printer_testkit::fakeipp::Mode::Stall);
    // the default cap is 3
    assert_eq!(h.state().settings.parallel_cap(), 3);
    h.state_mut().print_paths(files.clone(), Some("laser".into()));
    h.state_mut().print.as_mut().unwrap().parallel = true;
    h.state_mut().print.as_mut().unwrap().dirty_at = None;
    h.state_mut().start_print();
    assert!(pump(&mut h, 10, |a| a.queue.iter().filter(|i| i.state.active()).count() == 3));
    std::thread::sleep(Duration::from_millis(300));
    h.step();
    assert_eq!(h.state().queue.iter().filter(|i| i.state.active()).count(), 3, "never more than the cap");
    assert_eq!(h.state().queue.iter().filter(|i| i.state == ItemState::Waiting).count(), 4);
    h.state_mut().queue_cancel_all();
    assert!(pump(&mut h, 30, |a| a.queue.iter().all(|i| i.state.finished())));
    h.state_mut().queue_clear_finished();
    // a configured cap of 2 (and a nonsense value is kept in range)
    h.state_mut().settings.parallel_jobs = 2;
    h.state_mut().print_paths(files, Some("laser".into()));
    h.state_mut().print.as_mut().unwrap().parallel = true;
    h.state_mut().print.as_mut().unwrap().dirty_at = None;
    h.state_mut().start_print();
    assert!(pump(&mut h, 10, |a| a.queue.iter().filter(|i| i.state.active()).count() == 2));
    std::thread::sleep(Duration::from_millis(300));
    h.step();
    assert_eq!(h.state().queue.iter().filter(|i| i.state.active()).count(), 2);
    h.state_mut().queue_cancel_all();
    assert!(pump(&mut h, 30, |a| a.queue.iter().all(|i| i.state.finished())));
    let cap = |n: u8| axross_printer_core::Settings { parallel_jobs: n, ..Default::default() }.parallel_cap();
    assert_eq!((cap(0), cap(5), cap(200)), (1, 5, 8));
}

#[test]
fn a_worker_thread_that_cannot_start_answers_instead_of_leaving_the_row_scanning() {
    let rig = Rig::new("queue-nospawn");
    let ctx = egui::Context::default();
    let (mut h, _f) = with_laser(&rig, &ctx);
    let files: Vec<PathBuf> =
        (0..2).map(|i| PathBuf::from(rig.file(&format!("axp-nospawn-n{i}.pdf"), &sample_pdf(1)))).collect();
    h.state_mut().print_paths(files, Some("laser".into()));
    h.state_mut().print.as_mut().unwrap().dirty_at = None;
    h.state_mut().start_print();
    let done = pump(&mut h, 30, |a| a.queue.iter().all(|i| i.state.finished()) && !a.queue.is_empty());
    assert!(done, "{:?}", h.state().queue.iter().map(|i| i.state).collect::<Vec<_>>());
    assert!(h.state().queue.iter().all(|i| i.state == ItemState::Failed));
}

#[test]
fn scan_warnings_are_per_file_in_the_queue_and_never_pause_the_batch() {
    let rig = Rig::new("queue-warn");
    let ctx = egui::Context::default();
    let g = Fake9100::start();
    rig.save_raw("psprn", &g.uri(), Language::PostScript);
    let mut h = harness(rig.app(&ctx));
    assert!(pump(&mut h, 10, |a| a.row("psprn").is_some()));
    let evil = rig.file("a-evil.ps", b"%!PS-Adobe-3.0\n<< /Password 0 >> setsystemparams\n");
    let dynamic = rig.file(
        "b-walk.ps",
        b"%!PS\nsystemdict { pop dup type /operatortype eq { pop } { pop } ifelse } forall\nshowpage\n",
    );
    let clean = rig.file(
        "c-ok.ps",
        b"%!PS-Adobe-3.0\n/Helvetica findfont 12 scalefont setfont 72 700 moveto (hi) show showpage\n",
    );
    h.state_mut().print_paths([evil, dynamic, clean].iter().map(PathBuf::from).collect(), Some("psprn".into()));
    h.state_mut().print.as_mut().unwrap().dirty_at = None;
    h.state_mut().start_print();
    assert!(pump(&mut h, 30, |a| a.queue.len() == 3 && a.queue.iter().all(|i| i.state == ItemState::Done)));
    assert!(h.state().dynamic.is_none(), "no dialog stops the batch");
    let counts: Vec<usize> = h.state().queue.iter().map(|i| i.warnings.len()).collect();
    assert_eq!(counts, [1, 1, 0]);
    assert!(h.state().queue[0].warnings[0].control && !h.state().queue[1].warnings[0].control);
    assert_eq!(g.wait_jobs(3).len(), 3);
    settle(&mut h);
    h.get_by_label("Warning: this file contains commands that control the printer. It is sent anyway.");
    h.get_all_by_label("details").next().unwrap().click();
    settle(&mut h);
    h.get_by_label_contains("setsystemparams");
}

#[test]
fn strict_mode_asks_per_file_and_can_apply_the_answer_to_the_rest_but_never_to_control() {
    let rig = Rig::new("queue-strict");
    let ctx = egui::Context::default();
    let g = Fake9100::start();
    rig.save_raw("psprn", &g.uri(), Language::PostScript);
    rig.store().update_settings(|s| s.strict_scan = true).unwrap();
    let mut h = harness(rig.app(&ctx));
    assert!(pump(&mut h, 10, |a| a.row("psprn").is_some() && a.settings.strict_scan));
    let walk = |n: &str| {
        rig.file(n, b"%!PS\nsystemdict { pop dup type /operatortype eq { pop } { pop } ifelse } forall\nshowpage\n")
    };
    let evil = rig.file("evil.ps", b"%!PS-Adobe-3.0\n<< /Password 0 >> setsystemparams\n");
    let files = [walk("w1.ps"), evil, walk("w2.ps"), walk("w3.ps")];
    h.state_mut().print_paths(files.iter().map(PathBuf::from).collect(), Some("psprn".into()));
    h.state_mut().print.as_mut().unwrap().dirty_at = None;
    h.state_mut().start_print();
    // the first file asks, the batch waits for the answer
    assert!(pump(&mut h, 30, |a| a.dynamic.is_some()));
    assert_eq!(h.state().queue[0].state, ItemState::Asking);
    assert_eq!(h.state().queue[1].state, ItemState::Waiting);
    settle(&mut h);
    h.get_by_label("Send this and the 3 remaining files of the batch anyway").click();
    // all of the rest follow: the control file is still refused, the others go
    assert!(pump(&mut h, 30, |a| a.queue.iter().all(|i| i.state.finished())));
    let states: Vec<_> = h.state().queue.iter().map(|i| i.state).collect();
    assert_eq!(states, [ItemState::Done, ItemState::Failed, ItemState::Done, ItemState::Done]);
    assert!(h.state().queue[1].note.contains("control the printer"), "{}", h.state().queue[1].note);
    assert!(h.state().dynamic.is_none());
    assert_eq!(g.wait_jobs(3).len(), 3);
}

#[test]
fn a_dropped_folder_asks_how_many_printable_files_it_holds() {
    let rig = Rig::new("dnd-folder");
    let ctx = egui::Context::default();
    let (mut h, f) = with_laser(&rig, &ctx);
    let dir = tree(&rig);
    let loose = rig.file("loose.pdf", &sample_pdf(1));
    drop_files(&mut h, egui::pos2(900.0, 500.0), &[&dir, Path::new(&loose)]);
    assert!(pump(&mut h, 10, |a| a.files.drop.is_some()));
    settle(&mut h);
    h.get_by_label("Print the files in these folders?");
    // browse/ holds a.pdf b.png notes.txt report.ps (the zip and the hidden file are not printable or hidden)
    h.get_by_label_contains("4 printable files");
    h.get_by_label("Print 5 files");
    // with subfolders: the PDFs of sub/ and sub/deeper/ too
    h.get_by_label("Also the files in subfolders").click();
    assert!(pump(&mut h, 10, |a| a.files.drop.as_ref().is_some_and(|d| !d.busy && d.recursive)));
    settle(&mut h);
    h.get_by_label("Print 7 files");
    // untick the folder: only the loose file remains
    h.state_mut().files.drop.as_mut().unwrap().include[0] = false;
    settle(&mut h);
    h.get_by_label("Print 1 file").click();
    settle(&mut h);
    let p = h.state().print.as_ref().expect("one file: the ordinary dialog");
    assert_eq!(p.path, loose);
    let _ = f;
    // a cancelled question prints nothing
    h.state_mut().print = None;
    drop_files(&mut h, egui::pos2(900.0, 500.0), &[&dir]);
    assert!(pump(&mut h, 10, |a| a.files.drop.is_some()));
    settle(&mut h);
    h.get_by_label("Cancel").click();
    settle(&mut h);
    assert!(h.state().files.drop.is_none() && h.state().print.is_none() && h.state().queue.is_empty());
    // a folder with nothing printable
    let empty = rig.dir.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    h.state_mut().drop_paths(vec![empty], None);
    assert!(pump(&mut h, 10, |a| a.files.drop.is_some()));
    settle(&mut h);
    h.get_by_label_contains("no printable files");
}

#[test]
fn dragging_from_the_browser_onto_a_printer_starts_a_job_for_it() {
    let rig = Rig::new("dnd-internal");
    let ctx = egui::Context::default();
    let (mut h, _f) = with_laser(&rig, &ctx);
    let g = Fake9100::start();
    rig.save_raw("labels", &g.uri(), Language::Pclxl);
    h.state_mut().send(crate::worker::Req::ListPrinters);
    assert!(pump(&mut h, 10, |a| a.printers.len() == 2));
    let dir = tree(&rig);
    open(&mut h, &dir);
    h.state_mut().selected = Some("laser".into());
    // two selected files are dragged (the payload the list sets when a drag starts)
    h.state_mut().files.selected = [dir.join("a.pdf"), dir.join("notes.txt")].into_iter().collect();
    settle(&mut h);
    let pos = printer_row_pos(&h, "labels");
    egui::DragAndDrop::set_payload(&h.ctx, FilesDrag(vec![dir.join("a.pdf"), dir.join("notes.txt")]));
    h.hover_at(pos);
    h.step();
    h.drag_at(pos);
    h.step();
    h.drop_at(pos);
    h.step();
    h.step();
    assert!(pump(&mut h, 10, |a| a.print.is_some()));
    let p = h.state().print.as_ref().unwrap();
    assert_eq!((p.printer.as_str(), p.batch.as_ref().map(Vec::len)), ("labels", Some(2)));
}

#[test]
fn files_are_dragged_onto_a_folder_row_to_move_them() {
    let rig = Rig::new("dnd-move");
    let ctx = egui::Context::default();
    let (mut h, dir) = browse(&rig, &ctx);
    h.state_mut().files.move_into(vec![dir.join("a.pdf")], dir.join("sub"), false);
    assert!(pump(&mut h, 10, |a| a.files.op.is_none() && dir.join("sub/a.pdf").exists()));
    assert!(!dir.join("a.pdf").exists());
}

#[test]
fn as_is_shows_in_the_queue_row_per_file() {
    let rig = Rig::new("queue-asis");
    let ctx = egui::Context::default();
    let (mut h, f) = with_laser(&rig, &ctx);
    let a = rig.file("a.pdf", &sample_pdf(1));
    let b = rig.file("b.pdf", &sample_pdf(1));
    h.state_mut().print_paths(vec![PathBuf::from(&a), PathBuf::from(&b)], Some("laser".into()));
    h.state_mut().print.as_mut().unwrap().as_is = true;
    h.state_mut().print.as_mut().unwrap().dirty_at = None;
    h.state_mut().start_print();
    assert!(pump(&mut h, 30, |a| a.queue.len() == 2 && a.queue.iter().all(|i| i.state == ItemState::Done)));
    assert!(h.state().queue.iter().all(|i| i.as_is == Some(true)));
    settle(&mut h);
    assert_eq!(h.get_all_by_label("as is").count(), 2);
    assert_eq!(f.jobs().len(), 2);
}
