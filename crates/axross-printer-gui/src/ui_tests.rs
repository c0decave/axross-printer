//! The window under egui_kittest, against fake printers on loopback.

use crate::app::App;
use crate::testrig::{Rig, until};
use crate::theme;
use axross_printer_core::Language;
use axross_printer_testkit::fake9100::Fake9100;
use axross_printer_testkit::fakeipp::{FakeIpp, Mode, sha_hex};
use axross_printer_testkit::{CERT1, CERT2, sample_pdf};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use std::time::{Duration, Instant};

fn harness(app: App) -> Harness<'static, App> {
    Harness::builder()
        .with_size(egui::vec2(1280.0, 820.0))
        .with_context_setup(|c| theme::apply(c, true))
        .build_ui_state(|ui, app: &mut App| app.draw(ui), app)
}

fn pump(h: &mut Harness<'static, App>, secs: u64, mut cond: impl FnMut(&App) -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        h.step();
        if cond(h.state()) {
            h.step();
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

#[test]
fn the_list_shows_status_supplies_and_transports() {
    let rig = Rig::new("list");
    let f = FakeIpp::start(false);
    let r = Fake9100::start();
    rig.save("Office laser", &f.uri(), |_| {});
    rig.save_raw("Warehouse raw", &r.uri(), Language::Pclxl);
    let ctx = egui::Context::default();
    let mut h = harness(rig.app(&ctx));
    assert!(h.state().dark, "dark is the default");
    assert!(pump(&mut h, 10, |a| a.row("Office laser").is_some_and(|r| r.info.is_some())
        && a.row("Warehouse raw").is_some_and(|r| r.status().is_some())));
    // the plain-ipp printer is marked, the raw one too
    assert!(h.get_all_by_label("IPP").count() >= 1);
    h.get_by_label("RAW");
    assert!(h.get_all_by_label("Office laser").count() >= 1);
    // selected printer's details
    h.get_by_label("Magenta Toner");
    h.get_by_label("Black Toner");
    h.get_by_label("low");
    assert!(h.query_by_label("ready").is_some() || h.query_all_by_label("ready").count() > 0);
    // the supplies are the printer's own numbers
    let a = h.state();
    let s = &a.row("Office laser").unwrap().status().unwrap().supplies;
    assert_eq!((s[0].level, s[2].level, s[2].low), (Some(82), Some(7), true));
    // the second printer
    h.get_by_label("Warehouse raw").click();
    h.step();
    h.step();
    assert_eq!(h.state().selected.as_deref(), Some("Warehouse raw"));
    // theme toggle
    h.get_by_label("Paper").click();
    h.step();
    assert!(!h.state().dark);
}

#[test]
fn print_dialog_end_to_end() {
    let rig = Rig::new("print");
    let f = FakeIpp::start(false);
    rig.save("laser", &f.uri(), |_| {});
    let pdf = sample_pdf(3);
    let path = rig.file("doc.pdf", &pdf);
    let ctx = egui::Context::default();
    let mut h = harness(rig.app(&ctx));
    assert!(pump(&mut h, 10, |a| a.row("laser").is_some_and(|r| r.info.is_some())));
    h.get_by_label("Print...").click();
    assert!(pump(&mut h, 5, |a| a.print.is_some()));
    h.step();
    h.get_by_label("Two-sided");
    h.state_mut().print.as_mut().unwrap().path = path.clone();
    h.state_mut().print.as_mut().unwrap().dirty_at = Some(Instant::now() - Duration::from_secs(1));
    // the plan and the preview arrive
    assert!(pump(&mut h, 20, |a| a
        .print
        .as_ref()
        .is_some_and(|p| p.texture.is_some() && matches!(p.plan, Some(Ok(_))))));
    let p = h.state().print.as_ref().unwrap();
    assert_eq!(p.total, 3);
    assert!(
        p.plan.as_ref().unwrap().as_ref().unwrap().contains("application/pdf")
            || p.plan.as_ref().unwrap().as_ref().unwrap().contains("pdf")
    );
    h.get_by_label("1 / 3");
    // next page
    h.get_by_label(">").click();
    assert!(pump(&mut h, 20, |a| a
        .print
        .as_ref()
        .is_some_and(|p| p.page == 1 && p.texture.is_some() && !p.preview_busy)));
    h.get_by_label("2 / 3");
    // options: two copies, long edge
    h.state_mut().print.as_mut().unwrap().copies_text = "2".into();
    h.get_by_label("long edge").click();
    h.step();
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Print").click();
    assert!(pump(&mut h, 30, |a| a.print.as_ref().is_some_and(|p| p.done.is_some() || p.error.is_some())));
    let p = h.state().print.as_ref().unwrap();
    assert!(p.error.is_none(), "{:?}", p.error);
    assert!(p.done.as_ref().unwrap().contains("job 1"));
    let j = &f.jobs()[0];
    assert_eq!(j.data, pdf);
    let names: Vec<_> = j.attrs.iter().map(|a| a.name.as_str()).collect();
    assert!(names.contains(&"copies") && names.contains(&"sides"), "{names:?}");
    // the history has it
    assert!(pump(&mut h, 5, |a| !a.history.is_empty()));
}

#[test]
fn certificate_questions_are_asked_and_pins_stored() {
    let rig = Rig::new("trust");
    let f = FakeIpp::start(true);
    rig.save("secure", &f.uri(), |p| p.allow_plain_ipp = false);
    let ctx = egui::Context::default();
    let mut h = harness(rig.app(&ctx));
    // first contact: the question, nothing pinned, nothing sent
    assert!(pump(&mut h, 10, |a| a.trust.is_some()));
    h.get_by_label("Trust this printer's certificate?");
    let fp = axross_printer_core::error::fingerprint_display(&sha_hex(CERT1));
    h.get_by_label(&fp);
    assert_eq!(f.state.lock().unwrap().requests, 0);
    assert_eq!(rig.store().pin(&h.state().trust.as_ref().unwrap().cert.host).unwrap(), None);
    // refuse
    h.get_by_label("Cancel").click();
    h.step();
    assert!(h.state().trust.is_none());
    assert_eq!(f.state.lock().unwrap().requests, 0);
    // ask again and accept
    h.state_mut().selected = Some("secure".into());
    let n = "secure".to_string();
    h.state_mut().row_mut(&n).unwrap().loading = false;
    h.state_mut().refresh(&n);
    assert!(pump(&mut h, 10, |a| a.trust.is_some()));
    h.get_by_label("Trust and pin").click();
    assert!(pump(&mut h, 10, |a| a.row("secure").is_some_and(|r| r.info.is_some())));
    let hp = format!("127.0.0.1:{}", f.port);
    assert_eq!(rig.store().pin(&hp).unwrap().as_deref(), Some(sha_hex(CERT1).as_str()));
    h.get_by_label("Magenta Toner");
    // a changed certificate: hard error, replace only after the explicit confirmation
    let g = FakeIpp::start_with(true, CERT2, axross_printer_testkit::KEY2);
    let hp2 = format!("127.0.0.1:{}", g.port);
    rig.store().set_pin(&hp2, &sha_hex(CERT1)).unwrap();
    rig.save("moved", &g.uri(), |p| p.allow_plain_ipp = false);
    h.state().send(crate::worker::Req::ListPrinters);
    assert!(pump(&mut h, 10, |a| a.row("moved").is_some()));
    h.state_mut().refresh("moved");
    assert!(pump(&mut h, 10, |a| a.trust.as_ref().is_some_and(|t| t.old.is_some())));
    h.get_by_label("The printer's certificate CHANGED");
    assert_eq!(g.state.lock().unwrap().requests, 0);
    let replace = h.get_by_label("Replace the pin");
    assert!(replace.accesskit_node().is_disabled(), "disabled until the checkbox is ticked");
    h.get_by_label("Keep the old pin and stop").click();
    h.step();
    assert!(h.state().trust.is_none());
    assert_eq!(rig.store().pin(&hp2).unwrap().as_deref(), Some(sha_hex(CERT1).as_str()), "the old pin is kept");
}

#[test]
fn plain_ipp_is_warned_about_before_anything_is_sent() {
    let rig = Rig::new("plain");
    let f = FakeIpp::start(false);
    let ctx = egui::Context::default();
    let mut h = harness(rig.app(&ctx));
    h.state_mut().open_add(Some(f.uri()));
    h.state_mut().probe(f.uri());
    h.step();
    h.step();
    h.get_by_label("This address is plain ipp:// - not encrypted");
    assert_eq!(f.state.lock().unwrap().requests, 0, "no traffic before the opt-in");
    h.get_by_label("Use unencrypted ipp:// for this printer").click();
    assert!(pump(&mut h, 10, |a| a.add.as_ref().is_some_and(|d| d.probe.is_some())));
    assert!(f.state.lock().unwrap().requests > 0);
    h.get_by_label("Axross Test LaserJet 9000");
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Save printer").click();
    assert!(pump(&mut h, 10, |a| a.add.is_none() && a.row("Axross Test LaserJet 9000").is_some()));
    let saved = rig.store().find("Axross Test LaserJet 9000").unwrap().unwrap();
    assert!(saved.allow_plain_ipp);
    // the list marks it
    assert!(h.get_all_by_label("IPP").count() >= 1);
}

#[test]
fn declining_plain_ipp_sends_nothing() {
    let rig = Rig::new("plain-no");
    let f = FakeIpp::start(false);
    let ctx = egui::Context::default();
    let mut h = harness(rig.app(&ctx));
    h.state_mut().open_add(Some(f.uri()));
    h.state_mut().probe(f.uri());
    h.step();
    h.step();
    h.get_by_label("Do not").click();
    h.step();
    assert!(h.state().add.as_ref().unwrap().candidate.is_none());
    assert_eq!(f.state.lock().unwrap().requests, 0);
}

#[test]
fn raw_printer_needs_a_language_the_tool_never_guesses() {
    let rig = Rig::new("rawadd");
    let r = Fake9100::start();
    let ctx = egui::Context::default();
    let mut h = harness(rig.app(&ctx));
    h.state_mut().open_add(Some(r.uri()));
    h.state_mut().probe(r.uri());
    assert!(pump(&mut h, 10, |a| a.add.as_ref().is_some_and(|d| d.probe.is_some())));
    // the probe found the languages (PJL) and preselected the fixed preference
    assert_eq!(h.state().add.as_ref().unwrap().language, Some(Language::Pclxl));
    // with the language cleared, saving is refused with the reason
    h.state_mut().add.as_mut().unwrap().language = None;
    h.state_mut().add.as_mut().unwrap().name = "raw1".into();
    h.step();
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Save printer").click();
    h.step();
    h.step();
    assert!(h.state().add.as_ref().unwrap().error.as_ref().unwrap().contains("never guesses"));
    h.state_mut().add.as_mut().unwrap().language = Some(Language::Pcl);
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Save printer").click();
    assert!(pump(&mut h, 10, |a| a.add.is_none()));
    let s = rig.store().find("raw1").unwrap().unwrap();
    assert_eq!(s.language, Some(Language::Pcl));
    assert!(s.pjl, "PCL goes with PJL");
}

#[test]
fn a_hanging_printer_never_freezes_the_window() {
    let rig = Rig::new("freeze");
    let stall = FakeIpp::start(false);
    stall.set_mode(Mode::Stall);
    let stall2 = FakeIpp::start(true);
    stall2.set_mode(Mode::Stall);
    let r = Fake9100::start();
    r.set_mode(axross_printer_testkit::fake9100::Mode::Stall);
    rig.save("stalls", &stall.uri(), |_| {});
    rig.save("stalls-tls", &stall2.uri(), |_| {});
    rig.save_raw("stalls-raw", &r.uri(), Language::Pclxl);
    rig.save("blackhole", "ipp://192.0.2.1/ipp/print", |_| {});
    let ctx = egui::Context::default();
    let t0 = Instant::now();
    let mut h = harness(rig.app(&ctx));
    // the first frame: no waiting for any printer
    assert!(t0.elapsed() < Duration::from_secs(2), "first frame took {:?}", t0.elapsed());
    let mut worst = Duration::ZERO;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(3) {
        let t = Instant::now();
        h.step();
        worst = worst.max(t.elapsed());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(worst < Duration::from_millis(250), "slowest frame {worst:?}");
    // all of them are in the list, loading
    assert_eq!(h.state().printers.len(), 4);
    // open the print dialog with a document while everything hangs
    let path = rig.file("d.pdf", &sample_pdf(1));
    h.state_mut().selected = Some("stalls".into());
    h.state_mut().open_print(Some(path));
    let start = Instant::now();
    let mut worst = Duration::ZERO;
    while start.elapsed() < Duration::from_secs(3) {
        let t = Instant::now();
        h.step();
        worst = worst.max(t.elapsed());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(worst < Duration::from_millis(250), "slowest frame with the print dialog {worst:?}");
    // press Print against the hanging printer: the window stays alive, Cancel job works
    h.state_mut().print.as_mut().unwrap().dirty_at = None;
    h.state_mut().start_print();
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(2) {
        h.step();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(h.state().print.as_ref().unwrap().job.is_some());
    h.get_by_label("Cancel job").click();
    assert!(pump(&mut h, 20, |a| a.print.as_ref().is_some_and(|p| p.job.is_none())), "the cancelled job is over");
}

#[test]
fn the_queue_shows_pending_jobs_and_cancels_them() {
    let rig = Rig::new("queue");
    let f = FakeIpp::start(false);
    rig.save("laser", &f.uri(), |_| {});
    let pdf = rig.file("q.pdf", &sample_pdf(1));
    let ctx = egui::Context::default();
    let mut h = harness(rig.app(&ctx));
    assert!(pump(&mut h, 10, |a| a.row("laser").is_some_and(|r| r.info.is_some())));
    // a job the printer keeps pending
    h.state_mut().open_print(Some(pdf));
    h.state_mut().start_print();
    assert!(pump(&mut h, 20, |a| a.print.as_ref().is_some_and(|p| p.done.is_some())));
    f.state.lock().unwrap().jobs[0].state = 3;
    h.state_mut().print = None;
    h.state_mut().refresh("laser");
    assert!(pump(&mut h, 10, |a| a
        .row("laser")
        .is_some_and(|r| r.jobs.iter().any(|j| j.state == axross_printer_core::JobState::Pending))));
    assert!(h.get_all_by_label("q.pdf").count() >= 1);
    h.get_by_label_contains("pending");
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Cancel").click();
    let ok = until(10, || h.step(), || f.state.lock().unwrap().jobs[0].state == 7);
    assert!(ok, "toast {:?} ops {:?}", h.state().toast, f.state.lock().unwrap().ops);
}

#[test]
fn history_panel_and_clearing() {
    let rig = Rig::new("hist");
    let f = FakeIpp::start(false);
    rig.save("laser", &f.uri(), |_| {});
    let path = rig.file("h.pdf", &sample_pdf(1));
    let ctx = egui::Context::default();
    let mut h = harness(rig.app(&ctx));
    h.state_mut().open_print(Some(path));
    h.state_mut().start_print();
    assert!(pump(&mut h, 20, |a| a.print.as_ref().is_some_and(|p| p.done.is_some())));
    h.get_by_label("History").click();
    assert!(pump(&mut h, 5, |a| !a.history.is_empty()));
    assert!(h.get_all_by_label("h.pdf").count() >= 1);
    h.get_by_label("Clear").click();
    assert!(pump(&mut h, 5, |a| a.history.is_empty()));
}
