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

pub(crate) fn harness(app: App) -> Harness<'static, App> {
    Harness::builder()
        .with_size(egui::vec2(1280.0, 820.0))
        .with_context_setup(|c| theme::apply(c, true))
        .build_ui_state(|ui, app: &mut App| app.draw(ui), app)
}

pub(crate) fn pump(h: &mut Harness<'static, App>, secs: u64, mut cond: impl FnMut(&App) -> bool) -> bool {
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
    let t0 = crate::testrig::Frame::start();
    let mut h = harness(rig.app(&ctx));
    // the first frame: no waiting for any printer (CPU and blocked time; not the wait for a CPU)
    assert!(t0.cost() < Duration::from_secs(2), "first frame took {:?}", t0.cost());
    let mut worst = Duration::ZERO;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(3) {
        let t = crate::testrig::Frame::start();
        h.step();
        worst = worst.max(t.cost());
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
        let t = crate::testrig::Frame::start();
        h.step();
        worst = worst.max(t.cost());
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
    // (the finished print window is closed: it would cover the History button)
    h.state_mut().print = None;
    h.step();
    h.get_by_label("History").click();
    assert!(pump(&mut h, 5, |a| !a.history.is_empty()));
    assert!(h.get_all_by_label("h.pdf").count() >= 1);
    h.get_by_label("Clear").click();
    assert!(pump(&mut h, 5, |a| a.history.is_empty()));
}

fn cert(host: &str, fp: &str) -> Box<axross_printer_core::error::CertInfo> {
    Box::new(axross_printer_core::error::CertInfo { host: host.into(), sha256: fp.into(), ..Default::default() })
}

fn print_req(job: u64) -> crate::worker::PrintReq {
    crate::worker::PrintReq {
        job,
        printer: "b".into(),
        path: "x.pdf".into(),
        opts: Default::default(),
        allow_dynamic_ps: false,
    }
}

#[test]
fn a_trust_question_while_another_is_open_is_queued_and_never_left_spinning() {
    use crate::app::Retry;
    use axross_printer_core::Error;
    use axross_printer_core::error::TrustError;
    let rig = Rig::new("trust-queue");
    let ctx = egui::Context::default();
    let mut app = rig.app(&ctx);
    app.selected = Some("b".into());
    app.open_print(Some("x.pdf".into()));
    // an open question about printer A (a background refresh)
    app.failure(Error::Trust(TrustError::Unknown(cert("a:631", &"a".repeat(64)))), Retry::Info("a".into()), "info");
    assert!(app.trust.is_some());
    // the job's own question arrives meanwhile: it waits its turn, the job keeps
    // its state until then
    app.print.as_mut().unwrap().job = Some(7);
    app.failure(Error::Trust(TrustError::Unknown(cert("b:631", &"b".repeat(64)))), Retry::Print(print_req(7)), "print");
    assert_eq!(app.trust_queue.len(), 1, "queued, not dropped");
    assert_eq!(app.print.as_ref().unwrap().job, Some(7));
    // the same background question is not asked twice
    app.failure(Error::Trust(TrustError::Unknown(cert("a:631", &"a".repeat(64)))), Retry::Info("a".into()), "info");
    assert_eq!(app.trust_queue.len(), 1);
    // refusing the first brings the second
    app.trust_decided(false);
    assert_eq!(app.trust.as_ref().unwrap().cert.host, "b:631");
    assert!(app.trust_queue.is_empty());
    // refusing the job's question ends the job with a message
    app.trust_decided(false);
    let p = app.print.as_ref().unwrap();
    assert_eq!(p.job, None, "no spinner left behind");
    assert!(p.error.as_deref().unwrap_or("").contains("not trusted"), "{:?}", p.error);
    assert!(app.trust.is_none());
}

#[test]
fn a_flood_of_trust_questions_fails_the_job_with_a_next_step() {
    use crate::app::Retry;
    use axross_printer_core::Error;
    use axross_printer_core::error::TrustError;
    let rig = Rig::new("trust-flood");
    let ctx = egui::Context::default();
    let mut app = rig.app(&ctx);
    app.selected = Some("b".into());
    app.open_print(Some("x.pdf".into()));
    app.failure(
        Error::Trust(TrustError::Unknown(cert("a:631", &"a".repeat(64)))),
        Retry::Probe { addr: "a".into(), allow_plain: false },
        "probe",
    );
    for i in 0..16 {
        let host = format!("h{i}:631");
        app.failure(
            Error::Trust(TrustError::Unknown(cert(&host, &"c".repeat(64)))),
            Retry::Cancel { printer: host.clone(), id: i },
            "cancel",
        );
    }
    assert_eq!(app.trust_queue.len(), 16);
    app.print.as_mut().unwrap().job = Some(9);
    app.failure(Error::Trust(TrustError::Unknown(cert("b:631", &"b".repeat(64)))), Retry::Print(print_req(9)), "print");
    let p = app.print.as_ref().unwrap();
    assert_eq!(p.job, None);
    assert!(p.error.as_deref().unwrap_or("").contains("Print again"), "{:?}", p.error);
}

#[test]
fn the_about_box_carries_the_font_notices_and_matches_the_licence_file() {
    // the copy inside the crate (for packaging) is the file at the root
    let root = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../LICENSE-FONTS.txt")).unwrap();
    assert_eq!(root, crate::dialogs::FONT_LICENSES);
    for needle in [
        "SIL OPEN FONT LICENSE Version 1.1",
        "UBUNTU FONT LICENCE Version 1.0",
        "Source Foundry",
        "Bitstream",
        "Canonical",
    ] {
        assert!(root.contains(needle), "{needle}");
    }
    let rig = Rig::new("about");
    let ctx = egui::Context::default();
    let mut h = harness(rig.app(&ctx));
    h.get_by_label("About").click();
    h.step();
    h.step();
    assert!(h.state().about);
    h.get_by_label("Ubuntu-Light: Copyright 2010, 2011 Canonical Ltd., Ubuntu Font Licence 1.0");
    h.get_by_label("Noto Emoji: Copyright 2013 Google Inc., SIL Open Font License 1.1");
}

fn refusal(kind: axross_printer_core::error::RefusalKind) -> axross_printer_core::error::Refusal {
    axross_printer_core::error::Refusal {
        kind,
        reasons: vec![
            "PostScript forall over a dictionary at byte 12".into(),
            "PostScript stopped on a computed object at byte 80".into(),
        ],
        more: 2,
    }
}

#[test]
fn dynamic_postscript_opens_a_confirmation_with_the_reasons_and_the_safe_default() {
    use axross_printer_core::error::RefusalKind;
    let rig = Rig::new("dynamic-dialog");
    let ctx = egui::Context::default();
    let mut app = rig.app(&ctx);
    app.selected = Some("b".into());
    app.open_print(Some("x.ps".into()));
    app.print.as_mut().unwrap().job = Some(3);
    app.refused(3, "b", refusal(RefusalKind::DynamicCode));
    assert!(app.dynamic.is_some());
    assert_eq!(app.print.as_ref().unwrap().job, None, "no spinner behind the question");
    assert!(app.print.as_ref().unwrap().error.is_none(), "the dialog speaks, not a red line");
    let req = &app.dynamic.as_ref().unwrap().req;
    assert!(req.allow_dynamic_ps, "the retry carries the agreement, nothing else does");
    // the dialog itself, without the print dialog behind it (its widgets are
    // checked for accessible names by the harness)
    let mut app = rig.app(&ctx);
    app.dynamic = Some(crate::app::DynamicDialog {
        req: crate::worker::PrintReq {
            job: 3,
            printer: "b".into(),
            path: "x.ps".into(),
            opts: Default::default(),
            allow_dynamic_ps: true,
        },
        reasons: refusal(RefusalKind::DynamicCode).reasons,
        more: 2,
        item: None,
        batch_remaining: 0,
    });
    let mut h = harness(app);
    h.step();
    h.step();
    h.get_by_label("The printer would run code that cannot be checked");
    h.get_by_label("•  PostScript forall over a dictionary at byte 12");
    h.get_by_label("and 2 more");
    h.get_by_label("Send anyway (this file only)");
    // the default button declines
    h.get_by_label("Do not send").click();
    h.step();
    h.step();
    assert!(h.state().dynamic.is_none());
}

#[test]
fn agreeing_sends_the_job_again_with_the_override_and_control_is_never_offered() {
    use axross_printer_core::error::RefusalKind;
    let rig = Rig::new("dynamic-agree");
    let ctx = egui::Context::default();
    let mut app = rig.app(&ctx);
    app.selected = Some("b".into());
    app.open_print(Some("x.ps".into()));
    app.refused(3, "b", refusal(RefusalKind::DynamicCode));
    app.dynamic_decided(true);
    let p = app.print.as_ref().unwrap();
    assert!(p.job.is_some() && p.fraction == Some(0.0), "the job runs again");
    assert!(app.dynamic.is_none());
    // a named device operation: a message in the GUI's own words, no dialog
    let mut app = rig.app(&ctx);
    app.selected = Some("b".into());
    app.open_print(Some("x.ps".into()));
    app.refused(4, "b", refusal(RefusalKind::Control));
    assert!(app.dynamic.is_none());
    let e = app.print.as_ref().unwrap().error.clone().unwrap();
    assert!(e.contains("never sends") && e.contains("command line") && !e.contains("--allow-dynamic-ps"), "{e}");
}

#[test]
fn the_same_certificate_question_is_answered_once_for_every_queued_request() {
    use crate::app::Retry;
    use axross_printer_core::Error;
    use axross_printer_core::error::TrustError;
    let rig = Rig::new("trust-same");
    let ctx = egui::Context::default();
    let mut app = rig.app(&ctx);
    app.selected = Some("b".into());
    app.open_print(Some("x.pdf".into()));
    let changed =
        |host: &str, fp: &str| Error::Trust(TrustError::Changed { old_sha256: "0".repeat(64), new: cert(host, fp) });
    // a print and an unrelated refresh wait behind a question about printer A
    app.failure(Error::Trust(TrustError::Unknown(cert("a:631", &"a".repeat(64)))), Retry::Info("a".into()), "info");
    app.print.as_mut().unwrap().job = Some(5);
    app.failure(changed("b:631", &"b".repeat(64)), Retry::Print(print_req(5)), "print");
    app.failure(changed("b:631", &"b".repeat(64)), Retry::Probe { addr: "b".into(), allow_plain: false }, "probe");
    app.failure(changed("c:631", &"c".repeat(64)), Retry::Cancel { printer: "c".into(), id: 1 }, "cancel");
    assert_eq!(app.trust_queue.len(), 3);
    // answering the first moves to the B question
    app.trust_decided(false);
    assert_eq!(app.trust.as_ref().unwrap().cert.host, "b:631");
    // declining B ends BOTH of its requests; C is still waiting
    app.trust_decided(false);
    let p = app.print.as_ref().unwrap();
    assert_eq!(p.job, None, "the print was released, not left to ask again");
    assert!(app.add.is_none() || !app.add.as_ref().unwrap().probing);
    assert_eq!(app.trust.as_ref().unwrap().cert.host, "c:631");
    assert!(app.trust_queue.is_empty(), "the second B question is gone with the first");
}

fn ps_printer(rig: &Rig) -> Fake9100 {
    let f = Fake9100::start();
    rig.save("psprn", &f.uri(), |p| {
        p.language = Some(Language::PostScript);
        p.snmp = false;
    });
    f
}

fn print_and_wait(h: &mut Harness<'static, App>, path: &str) {
    h.state_mut().selected = Some("psprn".into());
    h.state_mut().open_print(Some(path.into()));
    h.state_mut().print.as_mut().unwrap().dirty_at = None;
    h.state_mut().start_print();
    assert!(pump(h, 30, |a| a.print.as_ref().is_some_and(|p| p.done.is_some() || p.error.is_some())));
}

#[test]
fn a_scan_finding_is_a_warning_in_the_dialog_and_the_file_is_sent() {
    let rig = Rig::new("scan-warn");
    let f = ps_printer(&rig);
    let evil = rig.file("evil.ps", b"%!PS-Adobe-3.0\n<< /Password 0 >> setsystemparams\n");
    let ctx = egui::Context::default();
    let mut h = harness(rig.app(&ctx));
    assert!(pump(&mut h, 10, |a| a.row("psprn").is_some_and(|r| r.status().is_some() || r.error.is_some())));
    print_and_wait(&mut h, &evil);
    let p = h.state().print.as_ref().unwrap();
    assert!(p.error.is_none(), "{:?}", p.error);
    assert!(p.done.is_some(), "sent although the file carries printer control");
    assert_eq!(p.scan_warnings.len(), 1);
    assert!(h.state().dynamic.is_none(), "no dialog stops the job");
    assert_eq!(f.wait_jobs(1).len(), 1);
    h.step();
    h.get_by_label("Warning: this file contains commands that control the printer. It is sent anyway.");
    assert!(h.query_by_label_contains("setsystemparams").is_none(), "reasons are behind the link");
    h.get_by_label("details").click();
    h.step();
    h.step();
    assert!(h.query_by_label_contains("setsystemparams").is_some());
}

#[test]
fn warnings_off_in_the_settings_means_no_warning_at_all() {
    let rig = Rig::new("scan-off");
    let f = ps_printer(&rig);
    let evil = rig.file("evil.ps", b"%!PS-Adobe-3.0\n<< /Password 0 >> setsystemparams\n");
    let ctx = egui::Context::default();
    let mut h = harness(rig.app(&ctx));
    assert!(pump(&mut h, 10, |a| a.row("psprn").is_some_and(|r| r.status().is_some() || r.error.is_some())));
    // the Settings window: both boxes as the defaults say
    h.get_by_label("Settings").click();
    h.step();
    h.step();
    assert!(h.state().settings.scan_warnings && !h.state().settings.strict_scan);
    h.get_by_label("Warn about printer-control commands and code that cannot be checked").click();
    assert!(pump(&mut h, 5, |a| !a.settings.scan_warnings));
    assert!(pump(&mut h, 5, |_| !rig.store().load_settings().unwrap().scan_warnings));
    print_and_wait(&mut h, &evil);
    let p = h.state().print.as_ref().unwrap();
    assert!(p.done.is_some() && p.scan_warnings.is_empty(), "{:?}", p.error);
    assert_eq!(f.wait_jobs(1).len(), 1);
}

#[test]
fn a_damaged_settings_file_keeps_strict_on_and_says_so() {
    let rig = Rig::new("scan-damaged");
    let f = ps_printer(&rig);
    rig.store().update_settings(|s| s.strict_scan = true).unwrap();
    std::fs::write(rig.store().dir().join("settings.toml"), "strict_scan = true\n= broken\n").unwrap();
    let evil = rig.file("evil.ps", b"%!PS-Adobe-3.0\n<< /Password 0 >> setsystemparams\n");
    let ctx = egui::Context::default();
    let mut h = harness(rig.app(&ctx));
    // the window goes on with strict ON, and tells the user about the damaged file
    assert!(pump(&mut h, 10, |a| a.settings.strict_scan));
    assert!(
        pump(&mut h, 10, |a| a.settings_warning.as_deref().is_some_and(|w| w.contains("settings.toml is damaged"))),
        "no loud notice"
    );
    print_and_wait(&mut h, &evil);
    let e = h.state().print.as_ref().unwrap().error.clone().unwrap();
    assert!(e.contains("never sends"), "{e}");
    assert!(f.jobs().is_empty());
}

#[test]
fn strict_mode_from_the_settings_refuses_control_and_keeps_the_dialog_for_dynamic_code() {
    let rig = Rig::new("scan-strict");
    let f = ps_printer(&rig);
    rig.store().update_settings(|s| s.strict_scan = true).unwrap();
    let evil = rig.file("evil.ps", b"%!PS-Adobe-3.0\n<< /Password 0 >> setsystemparams\n");
    let dynamic = rig.file(
        "walk.ps",
        b"%!PS\nsystemdict { pop dup type /operatortype eq { pop } { pop } ifelse } forall\nshowpage\n",
    );
    let ctx = egui::Context::default();
    let mut h = harness(rig.app(&ctx));
    assert!(pump(&mut h, 10, |a| a.settings.strict_scan));
    print_and_wait(&mut h, &evil);
    let e = h.state().print.as_ref().unwrap().error.clone().unwrap();
    assert!(e.contains("never sends"), "{e}");
    assert!(f.jobs().is_empty());
    // dynamic code: the old per-job dialog, only in strict mode
    h.state_mut().print = None;
    h.state_mut().open_print(Some(dynamic));
    h.state_mut().print.as_mut().unwrap().dirty_at = None;
    h.state_mut().start_print();
    assert!(pump(&mut h, 30, |a| a.dynamic.is_some()));
    h.get_by_label("The printer would run code that cannot be checked");
    h.state_mut().dynamic_decided(true);
    assert!(pump(&mut h, 30, |a| a.print.as_ref().is_some_and(|p| p.done.is_some())));
    assert_eq!(f.wait_jobs(1).len(), 1);
}

#[test]
fn the_as_is_checkbox_changes_the_plan_line_and_sends_the_files_bytes() {
    let rig = Rig::new("asis-box");
    let f = FakeIpp::start(false);
    rig.save("laser", &f.uri(), |_| {});
    let pdf = sample_pdf(2);
    let path = rig.file("doc.pdf", &pdf);
    let ctx = egui::Context::default();
    let mut h = harness(rig.app(&ctx));
    assert!(pump(&mut h, 10, |a| a.row("laser").is_some_and(|r| r.info.is_some())));
    h.state_mut().open_print(Some(path));
    h.state_mut().print.as_mut().unwrap().dirty_at = Some(Instant::now() - Duration::from_secs(1));
    assert!(pump(&mut h, 20, |a| a.print.as_ref().is_some_and(|p| matches!(p.plan, Some(Ok(_))))));
    h.get_by_label("Off: documents are converted for this printer when it needs it.");
    h.get_by_label("Send file as it is (no conversion)").click();
    h.step();
    h.get_by_label("The file's bytes go out unchanged: nothing is rendered or wrapped here. Options that need rendering are ignored.");
    h.state_mut().print.as_mut().unwrap().dirty_at = Some(Instant::now() - Duration::from_secs(1));
    assert!(pump(&mut h, 20, |a| a
        .print
        .as_ref()
        .is_some_and(|p| p.plan.as_ref().is_some_and(|r| r.as_ref().is_ok_and(|t| t.contains("as it is"))))));
    let plan = h.state().print.as_ref().unwrap().plan.clone().unwrap().unwrap();
    assert!(plan.contains("application/pdf") && plan.contains("IPP"), "{plan}");
    h.state_mut().print.as_mut().unwrap().dirty_at = None;
    h.state_mut().start_print();
    assert!(pump(&mut h, 30, |a| a.print.as_ref().is_some_and(|p| p.done.is_some() || p.error.is_some())));
    let p = h.state().print.as_ref().unwrap();
    assert!(p.error.is_none(), "{:?}", p.error);
    assert_eq!(p.went_as_is, Some(true));
    assert_eq!(f.jobs()[0].data, pdf);
}

#[test]
fn the_setting_and_the_printers_own_choice_decide_when_the_box_is_not_ticked() {
    let rig = Rig::new("asis-setting");
    let f = Fake9100::start();
    rig.save_raw("psprn", &f.uri(), Language::PostScript);
    let ps = rig
        .file("a.ps", b"%!PS-Adobe-3.0\n/Helvetica findfont 12 scalefont setfont 72 700 moveto (hi) show showpage\n");
    let ctx = egui::Context::default();
    let mut h = harness(rig.app(&ctx));
    assert!(pump(&mut h, 10, |a| a.row("psprn").is_some_and(|r| r.status().is_some() || r.error.is_some())));
    let plan_line = |h: &mut Harness<'static, App>| -> String {
        h.state_mut().selected = Some("psprn".into());
        h.state_mut().open_print(Some(ps.clone()));
        h.state_mut().print.as_mut().unwrap().dirty_at = Some(Instant::now() - Duration::from_secs(1));
        assert!(pump(h, 20, |a| a.print.as_ref().is_some_and(|p| matches!(p.plan, Some(Ok(_))))));
        let t = h.state().print.as_ref().unwrap().plan.clone().unwrap().unwrap();
        h.state_mut().print = None;
        t
    };
    assert!(!plan_line(&mut h).contains("as it is"), "off by default");
    // the Settings window
    h.get_by_label("Settings").click();
    h.step();
    h.step();
    h.get_by_label("Always send files as they are when possible").click();
    assert!(pump(&mut h, 5, |_| rig.store().load_settings().unwrap().as_is));
    assert!(plan_line(&mut h).contains("send the file as it is: application/postscript over raw 9100"));
    // the printer's own choice beats the setting: always convert
    h.state_mut().show_settings = false;
    h.step();
    h.step();
    let combos: Vec<_> = h.get_all_by_role(egui::accesskit::Role::ComboBox).collect();
    let mine = combos
        .iter()
        .find(|c| c.accesskit_node().value().is_some_and(|v| v.contains("files:")))
        .or(combos.first())
        .unwrap();
    mine.click();
    h.step();
    h.step();
    h.step();
    h.get_by_label("always convert").click();
    assert!(pump(&mut h, 5, |_| rig.store().find("psprn").unwrap().unwrap().as_is == Some(false)));
    assert!(pump(&mut h, 5, |a| a.row("psprn").is_some_and(|r| r.saved.as_is == Some(false))));
    assert!(!plan_line(&mut h).contains("as it is"));
}

/// A file named on the command line opens the print dialog once the printers are there, and nothing
/// is sent to the printer's queue before the user's click.
#[test]
fn a_file_given_at_the_start_is_shown_and_not_printed() {
    let rig = Rig::new("open-file");
    let printer = FakeIpp::start(false);
    let pdf = rig.file("given.pdf", &sample_pdf(1));
    let ctx = egui::Context::default();
    let mut app = rig.app(&ctx);
    app.open_files = vec![pdf.clone().into()];
    let mut h = harness(app);
    // no printer yet: the file waits
    for _ in 0..20 {
        h.step();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(h.state().print.is_none() && h.state().open_files.len() == 1);
    rig.save("laser", &printer.uri(), |_| {});
    h.state().send(crate::worker::Req::ListPrinters);
    assert!(pump(&mut h, 20, |a| a.print.as_ref().is_some_and(|p| p.path == pdf)), "no print dialog");
    let end = Instant::now() + Duration::from_secs(2);
    while Instant::now() < end {
        h.step();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(h.state().print.as_ref().is_some_and(|p| p.job.is_none()) && h.state().queue.is_empty());
    assert!(printer.jobs().is_empty());
}

/// A name that is not UTF-8 cannot be taken as text: it is left out and named, the others are shown.
#[cfg(unix)]
#[test]
fn a_file_name_that_is_not_utf8_is_left_out_and_named() {
    use std::os::unix::ffi::OsStrExt;
    let rig = Rig::new("not-utf8");
    let printer = FakeIpp::start(false);
    rig.save("laser", &printer.uri(), |_| {});
    let good = rig.file("good.pdf", &sample_pdf(1));
    let bad = rig.dir.join(std::ffi::OsStr::from_bytes(b"caf\xe9.pdf"));
    let ctx = egui::Context::default();
    let mut h = harness(rig.app(&ctx));
    assert!(pump(&mut h, 20, |a| !a.printers.is_empty()));
    h.state_mut().print_paths(vec![bad.clone()], None);
    assert!(h.state().print.is_none(), "a dialog for a file that cannot be read");
    h.state_mut().print_paths(vec![bad, good.clone().into()], None);
    let p = h.state().print.as_ref().expect("the other file's dialog");
    assert!(p.path == good && p.batch.is_none());
    let said = h.state().lasting.clone().unwrap_or_default();
    assert!(said.contains("caf\u{fffd}.pdf"), "{said}");
}

/// More files than one drop takes: the window says how many were left out.
#[test]
fn a_cut_at_5000_files_is_said() {
    let rig = Rig::new("cut");
    let printer = FakeIpp::start(false);
    rig.save("laser", &printer.uri(), |_| {});
    let pdf = std::path::PathBuf::from(rig.file("one.pdf", &sample_pdf(1)));
    let ctx = egui::Context::default();
    let mut h = harness(rig.app(&ctx));
    assert!(pump(&mut h, 20, |a| !a.printers.is_empty()));
    h.state_mut().drop_paths(vec![pdf; 5003], None);
    assert!(pump(&mut h, 30, |a| a.print.is_some()));
    assert_eq!(h.state().print.as_ref().unwrap().batch.as_ref().map(Vec::len), Some(5000));
    let said = h.state().lasting.clone().unwrap_or_default();
    assert!(said.contains("5000") && said.contains(" 3 "), "{said}");
}
