//! The notice "this printer also speaks IPPS - switch?" under egui_kittest,
//! against fake printers on loopback.

use crate::app::{App, Retry};
use crate::testrig::Rig;
use crate::ui_tests::{harness, pump};
use crate::worker::{Req, Trust};
use axross_printer_core::Language;
use axross_printer_core::store::Store;
use axross_printer_testkit::fake9100::Fake9100;
use axross_printer_testkit::fakeipp::{FakeIpp, Mode, sha_hex};
use axross_printer_testkit::{CERT1, sample_pdf};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use std::time::{Duration, Instant};

const SERIAL: &str = "SER12345";
const UUID: &str = "11111111-2222-3333-4444-555555555555";

struct Bench {
    rig: Rig,
    raw: Fake9100,
    ipps: FakeIpp,
}

/// A raw printer that says its serial number, and an IPPS printer with the
/// same one (certificate pinned when `pinned`), on loopback.
fn bench(tag: &str, pinned: bool) -> Bench {
    let rig = Rig::new(tag);
    let raw = Fake9100::start();
    raw.state.lock().unwrap().pjl[0].1 = format!("\"Axross Test LaserJet 9000\" SN:{SERIAL}");
    let ipps = FakeIpp::start(true);
    ipps.set_identity(UUID, SERIAL);
    if pinned {
        rig.store().set_pin(&format!("127.0.0.1:{}", ipps.port), &sha_hex(CERT1)).unwrap();
    }
    *rig.ports.borrow_mut() =
        axross_printer_engine::upgrade::ProbePorts { ipps: vec![ipps.port], ipp: 1, raw: raw.port, lpd: 1, snmp: 1 };
    rig.save("Laser", &raw.uri(), |p| {
        p.language = Some(Language::Pclxl);
        p.pjl = true;
        p.snmp = false;
    });
    Bench { rig, raw, ipps }
}

fn has_suggestion(a: &App) -> bool {
    a.row("Laser").and_then(|r| r.advice.as_ref()).is_some_and(|d| d.suggestion.is_some())
}

fn start(b: &Bench) -> Harness<'static, App> {
    let ctx = egui::Context::default();
    harness(b.rig.app(&ctx))
}

fn store(b: &Bench) -> Store {
    b.rig.store()
}

#[test]
fn the_notice_names_the_protocol_and_the_reasons_and_switch_keeps_the_old_profile() {
    let b = bench("upg-switch", true);
    let mut h = start(&b);
    assert!(pump(&mut h, 20, has_suggestion), "the notice appears");
    h.step();
    h.get_by_label_contains("This printer also speaks IPPS (encrypted, full status, supply levels");
    h.get_by_label_contains("duplex detection");
    h.get_by_label("Not now");
    h.get_by_label("Never for this printer");
    h.get_by_label("Switch").click();
    assert!(pump(&mut h, 20, |a| a.row("Laser").is_some_and(|r| r.saved.uri.starts_with("ipps://"))), "switched");
    let saved = store(&b).find("Laser").unwrap().unwrap();
    assert_eq!(saved.uri, b.ipps.uri());
    assert_eq!(saved.fallback.as_ref().map(|f| f.uri.clone()), Some(b.raw.uri()));
    assert_eq!(saved.fallback.as_ref().and_then(|f| f.language), Some(Language::Pclxl));
    h.step();
    assert!(h.query_by_label_contains("also speaks IPPS").is_none(), "the notice is gone");
    // the way back is on the page
    h.get_by_label("Switch back").click();
    assert!(pump(&mut h, 20, |a| a.row("Laser").is_some_and(|r| r.saved.uri.starts_with("socket://"))));
    assert_eq!(store(&b).find("Laser").unwrap().unwrap().uri, b.raw.uri());
    assert!(b.ipps.jobs().is_empty());
}

#[test]
fn not_now_hides_it_and_never_stops_the_probing() {
    let b = bench("upg-never", true);
    let mut h = start(&b);
    assert!(pump(&mut h, 20, has_suggestion));
    h.step();
    h.get_by_label("Not now").click();
    assert!(pump(&mut h, 10, |a| !has_suggestion(a)));
    assert!(pump(&mut h, 10, |_| store(&b).load_alt("Laser").is_some_and(|e| e.snooze_until > 0)), "saved");
    let e = store(&b).load_alt("Laser").unwrap();
    assert!(e.snooze_until > axross_printer_core::store::now_secs() && e.snooze_uri == b.ipps.uri());
    h.step();
    assert!(h.query_by_label_contains("also speaks IPPS").is_none());
    assert!(store(&b).find("Laser").unwrap().unwrap().fallback.is_none(), "not now changes nothing");
    // a fresh window: still hidden (the answer is cached, the choice kept)
    drop(h);
    let mut h = start(&b);
    assert!(!pump(&mut h, 3, has_suggestion));
    // never
    let b2 = bench("upg-never2", true);
    let mut h2 = start(&b2);
    assert!(pump(&mut h2, 20, has_suggestion));
    h2.step();
    h2.get_by_label("Never for this printer").click();
    assert!(pump(&mut h2, 10, |a| a.row("Laser").is_some_and(|r| r.saved.upgrade_never && r.advice.is_none())));
    assert!(pump(&mut h2, 10, |_| store(&b2).find("Laser").unwrap().unwrap().upgrade_never), "saved");
    let n = b2.ipps.requests();
    // a refresh and a restart: no more traffic, no notice
    h2.state_mut().refresh("Laser");
    drop(h2);
    let mut h3 = start(&b2);
    assert!(!pump(&mut h3, 3, has_suggestion));
    assert_eq!(b2.ipps.requests(), n, "never means never: no probe traffic");
}

#[test]
fn the_box_on_the_printer_page_turns_the_probing_off_and_on() {
    let b = bench("upg-box", true);
    store(&b)
        .upsert({
            let mut p = store(&b).find("Laser").unwrap().unwrap();
            p.no_probe = true;
            p
        })
        .unwrap();
    let mut h = start(&b);
    assert!(pump(&mut h, 10, |a| a.row("Laser").is_some_and(|r| r.info.is_some() || r.error.is_some())));
    assert!(!pump(&mut h, 2, has_suggestion));
    assert_eq!(b.ipps.requests(), 0, "do not probe: no probe traffic");
    h.get_by_label("look for better protocols").click();
    assert!(pump(&mut h, 20, has_suggestion), "checked again at once");
    assert!(!store(&b).find("Laser").unwrap().unwrap().no_probe);
}

/// Two checks can overlap (the one of the start, and one with discovery's answers): the one that
/// knows nothing may end between the switch and its certificate question.
#[test]
fn the_certificate_question_does_not_depend_on_the_last_check() {
    let b = bench("upg-overlap", false);
    let mut h = start(&b);
    assert!(pump(&mut h, 10, |a| a.row("Laser").is_some_and(|r| r.info.is_some() || r.error.is_some())));
    // (a switch goes by the stored result of the first check)
    assert!(pump(&mut h, 20, |a| a.row("Laser").is_some_and(|r| r.advice.is_some())));
    // (no advice on the row: a check without a suggestion was the last one)
    h.state_mut().row_mut("Laser").unwrap().advice = None;
    let target = b.ipps.uri();
    h.state_mut().send(Req::Switch { printer: "Laser".into(), target: target.clone(), trust: Trust::default() });
    assert!(pump(&mut h, 20, |a| a.trust.is_some()), "the user is asked");
    assert!(matches!(&h.state().trust.as_ref().unwrap().retry, Retry::Switch { target: t, .. } if *t == target));
}

#[test]
fn the_setting_switches_by_itself_with_a_pinned_certificate_and_asks_for_a_new_one() {
    // pinned: no click needed
    let b = bench("upg-auto", true);
    store(&b).update_settings(|s| s.auto_upgrade_ipps = true).unwrap();
    let mut h = start(&b);
    assert!(pump(&mut h, 20, |a| a.row("Laser").is_some_and(|r| r.saved.uri.starts_with("ipps://"))));
    assert!(store(&b).find("Laser").unwrap().unwrap().fallback.is_some());
    // off by default: the notice, no switch
    let b2 = bench("upg-auto-off", true);
    let mut h2 = start(&b2);
    assert!(pump(&mut h2, 20, has_suggestion));
    assert!(!pump(&mut h2, 2, |a| a.row("Laser").is_some_and(|r| r.saved.uri.starts_with("ipps://"))));
    // on, but the certificate is new: the trust dialog asks, and only the answer pins it
    let b3 = bench("upg-auto-trust", false);
    store(&b3).update_settings(|s| s.auto_upgrade_ipps = true).unwrap();
    // (no pin: the identity of the IPPS endpoint cannot be read before it; discovery's UUID proves it)
    let mut h3 = start(&b3);
    assert!(pump(&mut h3, 10, |a| a.row("Laser").is_some_and(|r| r.info.is_some() || r.error.is_some())));
    h3.state_mut().discovered = vec![axross_printer_discover::Discovered {
        name: "Laser".into(),
        make_model: String::new(),
        uuid: UUID.into(),
        uris: vec![
            axross_printer_core::PrinterUri::parse(&b3.raw.uri()).unwrap(),
            axross_printer_core::PrinterUri::parse(&b3.ipps.uri()).unwrap(),
        ],
        formats: vec![],
        languages: vec![],
        color: None,
        duplex: None,
        admin_url: String::new(),
        host: "laser.local".into(),
        off_network: false,
    }];
    // the raw printer answers PJL with its serial only; the baseline UUID comes from discovery
    h3.state_mut().check_upgrade("Laser", true);
    assert!(pump(&mut h3, 20, |a| a.trust.is_some()), "the user is asked");
    assert!(store(&b3).pin(&format!("127.0.0.1:{}", b3.ipps.port)).unwrap().is_none(), "nothing pinned yet");
    assert!(store(&b3).find("Laser").unwrap().unwrap().uri.starts_with("socket://"));
    h3.state_mut().trust_decided(true);
    assert!(pump(&mut h3, 20, |a| a.row("Laser").is_some_and(|r| r.saved.uri.starts_with("ipps://"))));
    assert_eq!(store(&b3).pin(&format!("127.0.0.1:{}", b3.ipps.port)).unwrap().unwrap(), sha_hex(CERT1));
    // declining leaves everything as it was
    let b4 = bench("upg-auto-decline", false);
    store(&b4).update_settings(|s| s.auto_upgrade_ipps = true).unwrap();
    let mut h4 = start(&b4);
    assert!(pump(&mut h4, 10, |a| a.row("Laser").is_some_and(|r| r.info.is_some() || r.error.is_some())));
    h4.state_mut().discovered = h3
        .state()
        .discovered
        .iter()
        .cloned()
        .map(|mut d| {
            d.uris = vec![
                axross_printer_core::PrinterUri::parse(&b4.raw.uri()).unwrap(),
                axross_printer_core::PrinterUri::parse(&b4.ipps.uri()).unwrap(),
            ];
            d
        })
        .collect();
    h4.state_mut().check_upgrade("Laser", true);
    assert!(pump(&mut h4, 20, |a| a.trust.is_some()));
    h4.state_mut().trust_decided(false);
    h4.step();
    assert!(store(&b4).find("Laser").unwrap().unwrap().uri.starts_with("socket://"));
    assert!(store(&b4).pin(&format!("127.0.0.1:{}", b4.ipps.port)).unwrap().is_none());
}

#[test]
fn a_stalling_port_never_freezes_the_window_and_never_delays_a_job() {
    let b = bench("upg-stall", true);
    b.ipps.set_mode(Mode::Stall);
    let path = b.rig.file("d.pdf", &sample_pdf(1));
    let mut h = start(&b);
    let mut worst = Duration::ZERO;
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(3) {
        let t = crate::testrig::Frame::start();
        h.step();
        worst = worst.max(t.cost());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(worst < Duration::from_millis(250), "slowest frame {worst:?}");
    // a job while the probe is stuck: sent at once
    h.state_mut().selected = Some("Laser".into());
    h.state_mut().open_print(Some(path));
    h.state_mut().print.as_mut().unwrap().dirty_at = None;
    h.state_mut().start_print();
    let t = Instant::now();
    assert!(pump(&mut h, 30, |a| a.print.as_ref().is_some_and(|p| p.done.is_some() || p.error.is_some())));
    assert!(h.state().print.as_ref().unwrap().done.is_some(), "{:?}", h.state().print.as_ref().unwrap().error);
    assert!(t.elapsed() < Duration::from_secs(8), "{:?}", t.elapsed());
    assert_eq!(b.raw.wait_jobs(1).len(), 1);
    assert!(!has_suggestion(h.state()));
}

#[test]
fn another_printer_on_the_other_port_gets_no_notice() {
    let b = bench("upg-other", true);
    b.ipps.set_identity("99999999-8888-7777-6666-555555555555", "OTHER9999");
    let mut h = start(&b);
    assert!(pump(&mut h, 10, |a| a.row("Laser").is_some_and(|r| r.advice.is_some())));
    h.step();
    assert!(!has_suggestion(h.state()));
    assert!(h.query_by_label_contains("also speaks").is_none());
}
