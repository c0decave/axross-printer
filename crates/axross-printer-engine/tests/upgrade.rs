//! Looking for a better protocol of the same printer, against fake printers
//! on loopback that offer different sets of protocols.

use axross_printer_core::store::{SavedPrinter, Store};
use axross_printer_core::{Error, PrinterUri, Scheme};
use axross_printer_discover::Discovered;
use axross_printer_engine::upgrade::{self, ProbePorts, UpgradeOpts, Verdict};
use axross_printer_engine::{Ctx, resolve};
use axross_printer_testkit::fake9100::Fake9100;
use axross_printer_testkit::fakeipp::{FakeIpp, Mode as IppMode, sha_hex};
use axross_printer_testkit::fakelpd::FakeLpd;
use axross_printer_testkit::{CERT1, CERT2};
use std::time::{Duration, Instant};

const SERIAL: &str = "SER12345";
const UUID: &str = "11111111-2222-3333-4444-555555555555";

struct Env {
    dir: std::path::PathBuf,
    ctx: Ctx,
    store: Store,
}

fn env(tag: &str) -> Env {
    let dir = std::env::temp_dir().join(format!("axp-upg-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let store = Store::at(&dir.join("cfg"));
    let mut ctx = Ctx::new(&store);
    ctx.timeout = Duration::from_secs(5);
    Env { dir, ctx, store }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Env {
    fn save(&self, name: &str, uri: &str, f: impl FnOnce(&mut SavedPrinter)) {
        let mut p = SavedPrinter { name: name.into(), uri: uri.into(), snmp: false, ..Default::default() };
        f(&mut p);
        self.store.upsert(p).unwrap();
    }
}

/// A port nothing listens on.
fn closed_port() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

fn ports(ipps: &[u16], ipp: u16, raw: u16, lpd: u16) -> ProbePorts {
    ProbePorts { ipps: ipps.to_vec(), ipp, raw, lpd, snmp: closed_port() }
}

fn opts(p: ProbePorts) -> UpgradeOpts {
    UpgradeOpts { ports: p, hints: Vec::new(), force: false, trust: None, budget: Duration::from_secs(5) }
}

fn pin(e: &Env, f: &FakeIpp, cert: &[u8]) {
    e.store.set_pin(&format!("127.0.0.1:{}", f.port), &sha_hex(cert)).unwrap();
}

/// A raw printer whose PJL `INFO ID` carries its serial number.
fn raw_with_serial(serial: &str) -> Fake9100 {
    let r = Fake9100::start();
    r.state.lock().unwrap().pjl[0].1 = format!("\"Axross Test LaserJet 9000\" SN:{serial}");
    r
}

fn hint(uuid: &str, uris: &[&str]) -> Discovered {
    Discovered {
        name: "Fake".into(),
        make_model: "Fake".into(),
        uuid: uuid.into(),
        uris: uris.iter().map(|u| PrinterUri::parse(u).unwrap()).collect(),
        formats: Vec::new(),
        languages: Vec::new(),
        color: None,
        duplex: None,
        admin_url: String::new(),
        host: "fake.local".into(),
        off_network: false,
    }
}

fn advise(e: &Env, name: &str, o: &UpgradeOpts) -> upgrade::Advice {
    let spec = resolve(&e.store, name).unwrap();
    upgrade::advise(&spec, &e.ctx, o).unwrap()
}

#[test]
fn ipps_next_to_9100_is_suggested_with_the_reasons_and_the_proof() {
    axross_printer_core::use_english_for_tests();
    let e = env("ipps9100");
    let raw = raw_with_serial(SERIAL);
    let ipps = FakeIpp::start(true);
    ipps.set_identity(UUID, SERIAL);
    pin(&e, &ipps, CERT1);
    e.save("laser", &raw.uri(), |p| {
        p.language = Some(axross_printer_core::Language::Pclxl);
        p.pjl = true;
    });
    let o = opts(ports(&[ipps.port], closed_port(), raw.port, closed_port()));
    let adv = advise(&e, "laser", &o);
    let s = adv.suggestion.clone().expect("a suggestion");
    assert_eq!(s.scheme, Scheme::Ipps);
    assert_eq!(s.target, ipps.uri());
    assert_eq!(s.proof, "serial");
    assert!(!s.needs_trust);
    for r in ["encrypted", "supply levels", "duplex detection", "format negotiation", "full status"] {
        assert!(s.reasons.iter().any(|x| x == r), "{r} in {:?}", s.reasons);
    }
    assert!(s.headline().starts_with("This printer also speaks IPPS (encrypted"), "{}", s.headline());
    // the probe asked read-only questions: no job anywhere
    assert!(ipps.jobs().is_empty() && raw.jobs().is_empty());
    let lines = upgrade::info_lines("laser", &adv);
    assert!(lines[0].starts_with("info: This printer also speaks IPPS"), "{lines:?}");
    assert!(lines[0].contains("upgrade -P laser --to ipps"), "{lines:?}");
}

#[test]
fn only_9100_next_to_lpd_is_proven_by_the_dns_sd_uuid_and_not_without_a_proof() {
    axross_printer_core::use_english_for_tests();
    let e = env("lpd9100");
    let lpd = FakeLpd::start();
    let raw = Fake9100::start();
    e.save("old", &lpd.uri("lp"), |p| p.language = Some(axross_printer_core::Language::Pclxl));
    let o0 = opts(ports(&[closed_port()], closed_port(), raw.port, lpd.port));
    // 9100 answers, but nothing says it is the same printer: not suggested
    let adv = advise(&e, "old", &o0);
    assert!(adv.suggestion.is_none(), "{adv:?}");
    assert!(adv.notes.iter().any(|n| n.contains("could not be shown to be this printer")), "{adv:?}");
    // discovery saw both under one UUID
    let mut o = o0.clone();
    o.hints =
        vec![hint(UUID, &[&format!("lpd://127.0.0.1:{}/lp", lpd.port), &format!("socket://127.0.0.1:{}", raw.port)])];
    o.force = true;
    let adv = advise(&e, "old", &o);
    let s = adv.suggestion.expect("suggested");
    assert_eq!((s.scheme, s.proof.as_str()), (Scheme::Socket, "dns-sd uuid"));
    assert_eq!(raw.state.lock().unwrap().pjl_connections, 0, "no PJL: the profile does not say the printer speaks it");
}

#[test]
fn a_different_uuid_on_the_other_port_is_never_suggested() {
    let e = env("different");
    let raw = raw_with_serial(SERIAL);
    let other = FakeIpp::start(true);
    other.set_identity("99999999-8888-7777-6666-555555555555", "OTHER9999");
    pin(&e, &other, CERT1);
    e.save("laser", &raw.uri(), |p| {
        p.language = Some(axross_printer_core::Language::Pclxl);
        p.pjl = true;
    });
    let adv = advise(&e, "laser", &opts(ports(&[other.port], closed_port(), raw.port, closed_port())));
    assert!(adv.suggestion.is_none(), "{adv:?}");
    assert!(adv.notes.iter().all(|n| !n.contains(&other.port.to_string())), "{adv:?}");
    let entry = e.store.load_alt("laser").unwrap();
    assert_eq!(entry.endpoints[0].verdict, "different");
    // switching to it by hand is refused too
    let err = upgrade::switch(&e.ctx, "laser", &other.uri()).unwrap_err();
    assert!(matches!(err, Error::Local(_)), "{err:?}");
    assert_eq!(e.store.find("laser").unwrap().unwrap().uri, raw.uri());
}

#[test]
fn a_matching_uuid_with_a_different_serial_is_a_veto() {
    let id1 = upgrade::Identity { uuid: UUID.into(), serial: "AAAA1111".into(), mac: String::new() };
    let id2 = upgrade::Identity { uuid: UUID.into(), serial: "BBBB2222".into(), mac: String::new() };
    assert_eq!(id1.compare(&id2), Verdict::Different);
    assert_eq!(
        id1.compare(&upgrade::Identity { uuid: UUID.into(), ..Default::default() }),
        Verdict::Same("uuid".into())
    );
    assert_eq!(id1.compare(&upgrade::Identity::default()), Verdict::Unknown);
    let mac = upgrade::Identity { mac: upgrade::norm_mac("00:1B:A9:0A:BC:DE"), ..Default::default() };
    assert_eq!(
        mac.compare(&upgrade::Identity { mac: upgrade::norm_mac("001ba90abcde"), ..Default::default() }),
        Verdict::Same("mac".into())
    );
    assert_eq!(upgrade::norm_serial("0000"), "");
    assert_eq!(
        upgrade::norm_uuid("urn:uuid:ABCDEF01-2345-6789-ABCD-EF0123456789"),
        "abcdef01-2345-6789-abcd-ef0123456789"
    );
}

#[test]
fn plain_ipp_is_suggested_only_when_the_printer_uses_something_worse_and_it_is_allowed() {
    axross_printer_core::use_english_for_tests();
    let e = env("plain");
    let raw = raw_with_serial(SERIAL);
    let plain = FakeIpp::start(false);
    plain.set_identity(UUID, SERIAL);
    e.save("laser", &raw.uri(), |p| {
        p.language = Some(axross_printer_core::Language::Pclxl);
        p.pjl = true;
    });
    let o = opts(ports(&[closed_port()], plain.port, raw.port, closed_port()));
    // not opted in: only mentioned
    let adv = advise(&e, "laser", &o);
    assert!(adv.suggestion.is_none(), "{adv:?}");
    assert!(adv.notes.iter().any(|n| n.contains("is available, unencrypted")), "{adv:?}");
    // the user allowed plain ipp:// for this printer
    e.save("laser", &raw.uri(), |p| {
        p.language = Some(axross_printer_core::Language::Pclxl);
        p.pjl = true;
        p.allow_plain_ipp = true;
    });
    let adv = advise(&e, "laser", &o);
    let s = adv.suggestion.expect("suggested now");
    assert_eq!(s.scheme, Scheme::Ipp);
    // a printer that already uses plain ipp:// is offered IPPS, not the other way round
    let ipps = FakeIpp::start(true);
    ipps.set_identity(UUID, SERIAL);
    pin(&e, &ipps, CERT1);
    e.save("plainp", &plain.uri(), |p| p.allow_plain_ipp = true);
    let o2 = opts(ports(&[ipps.port], plain.port, closed_port(), closed_port()));
    let adv = advise(&e, "plainp", &o2);
    let s = adv.suggestion.expect("ipps");
    assert_eq!(s.scheme, Scheme::Ipps);
    assert_eq!(s.reasons, vec!["encrypted"], "an IPP printer already has status and supplies");
}

#[test]
fn an_unpinned_certificate_needs_the_users_confirmation_before_anything_is_pinned() {
    let e = env("trust");
    let raw = raw_with_serial(SERIAL);
    let ipps = FakeIpp::start(true);
    ipps.set_identity(UUID, SERIAL);
    e.save("laser", &raw.uri(), |p| {
        p.language = Some(axross_printer_core::Language::Pclxl);
        p.pjl = true;
    });
    let o = opts(ports(&[ipps.port], closed_port(), raw.port, closed_port()));
    // nothing can be read over TLS before the pin: no proof, no suggestion
    let adv = advise(&e, "laser", &o);
    assert!(adv.suggestion.is_none(), "{adv:?}");
    assert!(e.store.pin(&format!("127.0.0.1:{}", ipps.port)).unwrap().is_none(), "the probe never pins");
    // the user confirmed the fingerprint: the identity is read and proven, still nothing pinned
    let mut o2 = o.clone();
    o2.force = true;
    o2.trust = Some((format!("127.0.0.1:{}", ipps.port), sha_hex(CERT1)));
    let adv = advise(&e, "laser", &o2);
    assert_eq!(adv.suggestion.as_ref().map(|s| s.scheme), Some(Scheme::Ipps));
    assert!(e.store.pin(&format!("127.0.0.1:{}", ipps.port)).unwrap().is_none());
    // the switch without the confirmation asks for it (the trust flow)
    let err = upgrade::switch(&e.ctx, "laser", &ipps.uri()).unwrap_err();
    assert!(matches!(err, Error::Trust(_)), "{err:?}");
    assert_eq!(e.store.find("laser").unwrap().unwrap().uri, raw.uri());
    // with it, the switch pins the certificate and keeps the old profile
    let mut c = e.ctx.clone();
    c.trust_fingerprint = Some(sha_hex(CERT1));
    let new = upgrade::switch(&c, "laser", &ipps.uri()).unwrap();
    assert_eq!(new.uri, ipps.uri());
    assert_eq!(e.store.pin(&format!("127.0.0.1:{}", ipps.port)).unwrap().unwrap(), sha_hex(CERT1));
    // a wrong fingerprint is not accepted
    let e2 = env("trust2");
    let f2 = FakeIpp::start_with(true, CERT2, axross_printer_testkit::KEY2);
    f2.set_identity(UUID, SERIAL);
    let raw2 = raw_with_serial(SERIAL);
    e2.save("l", &raw2.uri(), |p| {
        p.language = Some(axross_printer_core::Language::Pclxl);
        p.pjl = true;
    });
    let mut o3 = opts(ports(&[f2.port], closed_port(), raw2.port, closed_port()));
    o3.trust = Some((format!("127.0.0.1:{}", f2.port), sha_hex(CERT1)));
    let adv = advise(&e2, "l", &o3);
    assert!(adv.suggestion.is_none(), "{adv:?}");
}

#[test]
fn the_switch_keeps_the_old_profile_as_fallback_and_can_go_back() {
    let e = env("switch");
    let raw = raw_with_serial(SERIAL);
    let ipps = FakeIpp::start(true);
    ipps.set_identity(UUID, SERIAL);
    pin(&e, &ipps, CERT1);
    e.save("laser", &raw.uri(), |p| {
        p.language = Some(axross_printer_core::Language::Pclxl);
        p.pjl = true;
        p.duplex = true;
        p.paper = Some("a4".into());
    });
    let o = opts(ports(&[ipps.port], closed_port(), raw.port, closed_port()));
    let adv = advise(&e, "laser", &o);
    let target = adv.suggestion.unwrap().target;
    let new = upgrade::switch(&e.ctx, "laser", &target).unwrap();
    assert_eq!(new.uri, ipps.uri());
    assert_eq!(new.language, None);
    assert!(!new.pjl && new.duplex && new.paper.as_deref() == Some("a4"), "the user's choices stay");
    let fb = new.fallback.as_ref().expect("fallback");
    assert_eq!(
        (fb.uri.as_str(), fb.language, fb.pjl),
        (raw.uri().as_str(), Some(axross_printer_core::Language::Pclxl), true)
    );
    assert!(fb.fallback.is_none());
    assert_eq!(e.store.find("laser").unwrap().unwrap(), new);
    // back, and the two swap
    let back = upgrade::revert(&e.store, "laser").unwrap();
    assert_eq!(back.uri, raw.uri());
    assert_eq!(back.fallback.as_ref().unwrap().uri, ipps.uri());
    // it is not suggested again right away
    let adv = advise(&e, "laser", &UpgradeOpts { force: true, ..o.clone() });
    assert!(adv.suggestion.is_none(), "{adv:?}");
    // a printer without an earlier profile cannot go back
    e.save("plain", &raw.uri(), |p| p.language = Some(axross_printer_core::Language::Pcl));
    assert!(matches!(upgrade::revert(&e.store, "plain"), Err(Error::Usage(_))));
}

#[test]
fn the_switch_checks_the_identity_again() {
    axross_printer_core::use_english_for_tests();
    let e = env("recheck");
    let raw = raw_with_serial(SERIAL);
    let ipps = FakeIpp::start(true);
    ipps.set_identity(UUID, SERIAL);
    pin(&e, &ipps, CERT1);
    e.save("laser", &raw.uri(), |p| {
        p.language = Some(axross_printer_core::Language::Pclxl);
        p.pjl = true;
    });
    let o = opts(ports(&[ipps.port], closed_port(), raw.port, closed_port()));
    let target = advise(&e, "laser", &o).suggestion.unwrap().target;
    // somebody else answers on that port now
    ipps.set_identity("99999999-8888-7777-6666-555555555555", "OTHER9999");
    let err = upgrade::switch(&e.ctx, "laser", &target).unwrap_err();
    assert!(err.to_string().contains("another printer"), "{err}");
    assert_eq!(e.store.find("laser").unwrap().unwrap().uri, raw.uri());
}

#[test]
fn never_and_snooze_and_do_not_probe_are_respected_and_do_not_probe_sends_no_traffic() {
    let e = env("never");
    let raw = raw_with_serial(SERIAL);
    let ipps = FakeIpp::start(true);
    ipps.set_identity(UUID, SERIAL);
    pin(&e, &ipps, CERT1);
    e.save("laser", &raw.uri(), |p| {
        p.language = Some(axross_printer_core::Language::Pclxl);
        p.pjl = true;
    });
    let o = opts(ports(&[ipps.port], closed_port(), raw.port, closed_port()));
    // do not probe: no traffic, no advice
    upgrade::set_no_probe(&e.store, "laser", true).unwrap();
    let before = (ipps.requests(), raw.state.lock().unwrap().connections);
    let adv = advise(&e, "laser", &UpgradeOpts { force: true, ..o.clone() });
    assert!(adv.suggestion.is_none() && adv.notes.is_empty());
    assert_eq!((ipps.requests(), raw.state.lock().unwrap().connections), before);
    assert!(e.store.load_alt("laser").is_none());
    upgrade::set_no_probe(&e.store, "laser", false).unwrap();
    // not now: hidden, and it survives a re-check
    let target = advise(&e, "laser", &o).suggestion.unwrap().target;
    upgrade::snooze(&e.store, "laser", &target).unwrap();
    assert!(advise(&e, "laser", &o).suggestion.is_none());
    assert!(advise(&e, "laser", &UpgradeOpts { force: true, ..o.clone() }).suggestion.is_none());
    // never: no suggestion and no probing at all
    upgrade::never(&e.store, "laser").unwrap();
    let before = (ipps.requests(), raw.state.lock().unwrap().connections);
    let adv = advise(&e, "laser", &UpgradeOpts { force: true, ..o.clone() });
    assert!(adv.suggestion.is_none());
    assert_eq!((ipps.requests(), raw.state.lock().unwrap().connections), before);
    assert!(e.store.find("laser").unwrap().unwrap().upgrade_never);
}

#[test]
fn the_answer_is_cached_for_a_day_and_checked_again_after_a_failure_or_an_address_change() {
    let e = env("cache");
    let raw = raw_with_serial(SERIAL);
    let ipps = FakeIpp::start(true);
    ipps.set_identity(UUID, SERIAL);
    pin(&e, &ipps, CERT1);
    e.save("laser", &raw.uri(), |p| {
        p.language = Some(axross_printer_core::Language::Pclxl);
        p.pjl = true;
    });
    let o = opts(ports(&[ipps.port], closed_port(), raw.port, closed_port()));
    assert!(advise(&e, "laser", &o).suggestion.is_some());
    let n = ipps.requests();
    assert!(n > 0);
    // fresh: answered from the store, no traffic
    let adv = advise(&e, "laser", &o);
    assert!(adv.suggestion.is_some());
    assert_eq!(ipps.requests(), n);
    // a failure: the next success looks again
    upgrade::note_failure(&e.store, "laser");
    advise(&e, "laser", &o);
    assert!(ipps.requests() > n);
    let n = ipps.requests();
    advise(&e, "laser", &o);
    assert_eq!(ipps.requests(), n, "and then it is cached again");
    // a day later
    e.store.update_alt("laser", |x| x.checked -= upgrade::RECHECK_SECS + 5).unwrap();
    advise(&e, "laser", &o);
    assert!(ipps.requests() > n);
    let n = ipps.requests();
    // the address changed
    e.save("laser", &format!("socket://127.0.0.1:{}", raw.port), |p| {
        p.language = Some(axross_printer_core::Language::Pclxl);
        p.pjl = true;
    });
    assert!(upgrade::is_due(
        e.store.load_alt("laser").as_ref(),
        "socket://localhost:9100",
        axross_printer_core::store::now_secs()
    ));
    let mut spec = resolve(&e.store, "laser").unwrap();
    spec.uri.host = "localhost".into();
    let _ = upgrade::advise(&spec, &e.ctx, &o);
    assert!(ipps.requests() >= n);
}

#[test]
fn stalling_endpoints_end_within_the_budget_and_a_cancel_ends_the_probe_at_once() {
    let e = env("stall");
    let raw = raw_with_serial(SERIAL);
    let ipps = FakeIpp::start(true);
    ipps.set_mode(IppMode::Stall);
    pin(&e, &ipps, CERT1);
    let lpd = FakeLpd::start();
    lpd.state.lock().unwrap().stall = true;
    e.save("laser", &raw.uri(), |p| {
        p.language = Some(axross_printer_core::Language::Pclxl);
        p.pjl = true;
    });
    let mut o = opts(ports(&[ipps.port], closed_port(), raw.port, lpd.port));
    o.budget = Duration::from_millis(1500);
    let t = Instant::now();
    let adv = advise(&e, "laser", &o);
    assert!(t.elapsed() < Duration::from_secs(4), "{:?}", t.elapsed());
    assert!(adv.suggestion.is_none());
    // the caller cancels: the probe returns at once
    let mut o = opts(ports(&[ipps.port], closed_port(), raw.port, lpd.port));
    o.force = true;
    let spec = resolve(&e.store, "laser").unwrap();
    let ctx = e.ctx.clone();
    let c2 = ctx.cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        c2.cancel();
    });
    let t = Instant::now();
    let r = upgrade::advise(&spec, &ctx, &o);
    assert!(matches!(r, Err(Error::Cancelled)), "{r:?}");
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
}

#[test]
fn the_auto_upgrade_setting_switches_only_when_on_and_only_with_a_pinned_certificate() {
    let e = env("auto");
    let raw = raw_with_serial(SERIAL);
    let ipps = FakeIpp::start(true);
    ipps.set_identity(UUID, SERIAL);
    e.save("laser", &raw.uri(), |p| {
        p.language = Some(axross_printer_core::Language::Pclxl);
        p.pjl = true;
    });
    let mut o = opts(ports(&[ipps.port], closed_port(), raw.port, closed_port()));
    o.trust = Some((format!("127.0.0.1:{}", ipps.port), sha_hex(CERT1)));
    let adv = advise(&e, "laser", &o);
    assert!(adv.suggestion.is_some());
    let off = axross_printer_core::Settings::default();
    let on = axross_printer_core::Settings { auto_upgrade_ipps: true, ..Default::default() };
    assert!(!off.auto_upgrade_ipps, "off by default");
    assert!(upgrade::auto_switch(&e.ctx, "laser", &adv, &off).unwrap().is_none());
    // on, but the certificate was never pinned: the user's confirmation is needed
    let mut adv2 = adv.clone();
    adv2.suggestion.as_mut().unwrap().needs_trust = true;
    assert!(upgrade::auto_switch(&e.ctx, "laser", &adv2, &on).unwrap().is_none());
    assert_eq!(e.store.find("laser").unwrap().unwrap().uri, raw.uri());
    // pinned (confirmed once): switched by itself
    pin(&e, &ipps, CERT1);
    let o = opts(ports(&[ipps.port], closed_port(), raw.port, closed_port()));
    let adv = advise(&e, "laser", &UpgradeOpts { force: true, ..o });
    let new = upgrade::auto_switch(&e.ctx, "laser", &adv, &on).unwrap().expect("switched");
    assert_eq!(new.uri, ipps.uri());
    assert!(new.fallback.is_some());
}

#[test]
fn a_usb_printer_that_is_also_on_the_network_is_shown_never_pushed() {
    axross_printer_core::use_english_for_tests();
    let e = env("usb");
    let ipps = FakeIpp::start(true);
    ipps.set_identity(UUID, SERIAL);
    pin(&e, &ipps, CERT1);
    let other = FakeIpp::start(true);
    other.set_identity("99999999-8888-7777-6666-555555555555", "OTHER9999");
    pin(&e, &other, CERT1);
    e.save("net", &ipps.uri(), |_| {});
    e.save("elsewhere", &other.uri(), |_| {});
    e.save("usbp", &format!("usb://Axross/Test%20LaserJet%209000?serial={SERIAL}"), |p| {
        p.language = Some(axross_printer_core::Language::Pclxl)
    });
    let o = opts(ports(&[ipps.port], closed_port(), closed_port(), closed_port()));
    let adv = advise(&e, "usbp", &o);
    assert!(adv.suggestion.is_none(), "USB is never pushed to switch: {adv:?}");
    assert_eq!(adv.notes.len(), 1, "{adv:?}");
    assert!(adv.notes[0].contains(&ipps.uri()) && adv.notes[0].contains("serial"), "{adv:?}");
}

#[test]
fn ports_parse_strictly() {
    assert_eq!(ProbePorts::parse("").unwrap(), ProbePorts::default());
    let p = ProbePorts::parse("ipps=1,2;ipp=3;raw=4;lpd=5;snmp=6").unwrap();
    assert_eq!((p.ipps, p.ipp, p.raw, p.lpd, p.snmp), (vec![1, 2], 3, 4, 5, 6));
    assert!(ProbePorts::parse("ipps=x").is_none());
    assert!(ProbePorts::parse("evil=1").is_none());
    assert!(ProbePorts::parse("raw=0").is_none());
}

#[test]
fn pjl_serial_numbers_are_found_in_the_usual_spellings() {
    let l = |s: &str| vec![s.to_string()];
    assert_eq!(upgrade::pjl_serial(&l("\"LaserJet 400\" SN:abc12345")), "ABC12345");
    assert_eq!(upgrade::pjl_serial(&l("SERIALNUMBER=XYZ98765")), "XYZ98765");
    assert_eq!(upgrade::pjl_serial(&l("\"HP LaserJet 4\"")), "");
}

#[test]
fn a_usb_probe_never_contacts_printers_marked_do_not_probe_or_never() {
    let e = env("usb-noprobe");
    let quiet = FakeIpp::start(true);
    quiet.set_identity(UUID, SERIAL);
    pin(&e, &quiet, CERT1);
    let never = FakeIpp::start(true);
    never.set_identity(UUID, SERIAL);
    pin(&e, &never, CERT1);
    let fine = FakeIpp::start(true);
    fine.set_identity(UUID, SERIAL);
    pin(&e, &fine, CERT1);
    // (the marked printers are on the host name `localhost`, the other one on 127.0.0.1: two hosts)
    e.save("quiet", &quiet.uri().replace("127.0.0.1", "localhost"), |p| p.no_probe = true);
    e.save("never", &never.uri().replace("127.0.0.1", "localhost"), |p| p.upgrade_never = true);
    e.save("fine", &fine.uri(), |_| {});
    e.save("usbp", &format!("usb://Axross/Test%20LaserJet%209000?serial={SERIAL}"), |_| {});
    let o = opts(ports(&[fine.port], closed_port(), closed_port(), closed_port()));
    let spec = resolve(&e.store, "usbp").unwrap();
    let _ = upgrade::probe(&spec, &e.ctx, &o).unwrap();
    assert_eq!(quiet.requests(), 0, "do not probe");
    assert_eq!(never.requests(), 0, "never");
    assert!(fine.requests() > 0, "an unmarked printer is still asked");
    // discovery naming the marked host does not bring it back
    let mut o2 = o.clone();
    o2.hints = vec![hint(UUID, &[&quiet.uri().replace("127.0.0.1", "localhost")])];
    let _ = upgrade::probe(&spec, &e.ctx, &o2).unwrap();
    assert_eq!((quiet.requests(), never.requests()), (0, 0));
}

#[test]
fn a_matching_serial_alone_never_moves_a_usb_printer_to_another_host() {
    axross_printer_core::use_english_for_tests();
    let e = env("usb-switch");
    let ipps = FakeIpp::start(true);
    ipps.set_identity(UUID, SERIAL);
    pin(&e, &ipps, CERT1);
    e.save("net", &ipps.uri(), |_| {});
    let usb = format!("usb://Axross/Test%20LaserJet%209000?serial={SERIAL}");
    e.save("usbp", &usb, |p| p.language = Some(axross_printer_core::Language::Pclxl));
    let o = opts(ports(&[ipps.port], closed_port(), closed_port(), closed_port()));
    let adv = advise(&e, "usbp", &o);
    assert!(adv.suggestion.is_none());
    let target = ipps.uri();
    let mut ctx = e.ctx.clone();
    ctx.auth = Some(("alice".into(), "secret".into()));
    // not confirmed: refused, with the warning
    let err = upgrade::switch(&ctx, "usbp", &target).unwrap_err();
    assert!(err.to_string().contains("weakly proven") && err.to_string().contains("--confirm-other-host"), "{err}");
    assert_eq!(e.store.find("usbp").unwrap().unwrap().uri, usb);
    // confirmed, but only the serial number proves it: still refused
    let so = upgrade::SwitchOpts { confirm_other_host: true };
    let err = upgrade::switch_with(&ctx, "usbp", &target, so).unwrap_err();
    assert!(err.to_string().contains("weakly proven"), "{err}");
    assert_eq!(e.store.find("usbp").unwrap().unwrap().uri, usb, "nothing was changed");
    assert!(ipps.state.lock().unwrap().auth_headers.is_empty(), "the password never went to the other host");
    // a second, independent identifier (the UUID the user's records have) and the confirmation: allowed
    e.store.update_alt("usbp", |a| a.uuid = UUID.into()).unwrap();
    let new = upgrade::switch_with(&ctx, "usbp", &target, so).unwrap();
    assert_eq!(new.uri, ipps.uri());
    assert!(
        ipps.state.lock().unwrap().auth_headers.is_empty(),
        "credentials are not sent to a host the profile did not name"
    );
}

#[test]
fn a_network_printer_is_never_switched_to_another_host() {
    axross_printer_core::use_english_for_tests();
    let e = env("net-switch");
    let a = FakeIpp::start(true);
    a.set_identity(UUID, SERIAL);
    pin(&e, &a, CERT1);
    e.save("laser", &a.uri(), |_| {});
    // a probe result that names an endpoint on a different host (a stale or planted cache entry)
    let mut entry = upgrade::probe(
        &resolve(&e.store, "laser").unwrap(),
        &e.ctx,
        &opts(ports(&[a.port], closed_port(), closed_port(), closed_port())),
    )
    .unwrap();
    entry.endpoints.push(axross_printer_core::store::AltEndpoint {
        uri: "ipps://evil.example:631/ipp/print".into(),
        verdict: "same".into(),
        proof: "serial".into(),
        needs_trust: false,
        features: Vec::new(),
        note: String::new(),
    });
    e.store.update_alt("laser", |x| *x = entry.clone()).unwrap();
    let err = upgrade::switch(&e.ctx, "laser", "ipps://evil.example:631/ipp/print").unwrap_err();
    assert!(err.to_string().contains("another host"), "{err}");
    assert_eq!(e.store.find("laser").unwrap().unwrap().uri, a.uri());
}

#[test]
fn a_word_that_only_contains_sn_is_no_serial_number() {
    let l = |s: &str| vec![s.to_string()];
    assert_eq!(upgrade::pjl_serial(&l("SNAPSHOT 1234")), "");
    assert_eq!(upgrade::pjl_serial(&l("MODEL=X1 SNAPSHOT=ABCDEFG")), "");
    assert_eq!(upgrade::pjl_serial(&l("\"LaserJet\" SN:abc12345")), "ABC12345");
    assert_eq!(upgrade::pjl_serial(&l("XSN:ZZZZ1111 SN=GOOD5555")), "GOOD5555");
}

#[test]
fn an_identity_copied_from_the_plain_listener_does_not_stand_in_for_the_tls_endpoint() {
    axross_printer_core::use_english_for_tests();
    let e = env("copied-identity");
    let raw = Fake9100::start();
    // an IPPS endpoint that says nothing about who it is
    let ipps = FakeIpp::start(true);
    ipps.state.lock().unwrap().attrs.retain(|a| a.name != "printer-uuid" && a.name != "printer-device-id");
    pin(&e, &ipps, CERT1);
    e.save("laser", &raw.uri(), |p| p.language = Some(axross_printer_core::Language::Pclxl));
    let ep = |needs_trust: bool| axross_printer_core::store::AltEndpoint {
        uri: ipps.uri(),
        verdict: "same".into(),
        proof: "uuid".into(),
        needs_trust,
        features: Vec::new(),
        note: String::new(),
    };
    let entry = |needs_trust: bool| axross_printer_core::store::AltEntry {
        name: "laser".into(),
        uri: raw.uri(),
        checked: axross_printer_core::store::now_secs(),
        uuid: UUID.into(),
        serial: SERIAL.into(),
        endpoints: vec![ep(needs_trust)],
        ..Default::default()
    };
    // the "same" was copied from the plain listener (needs_trust at probe time): not enough
    e.store.update_alt("laser", |x| *x = entry(true)).unwrap();
    let err = upgrade::switch(&e.ctx, "laser", &ipps.uri()).unwrap_err();
    assert!(err.to_string().contains("could not be shown to be the same printer"), "{err}");
    assert_eq!(e.store.find("laser").unwrap().unwrap().uri, raw.uri());
    // a "same" that was read over a pinned certificate still stands
    e.store.update_alt("laser", |x| *x = entry(false)).unwrap();
    upgrade::switch(&e.ctx, "laser", &ipps.uri()).unwrap();
    // and an endpoint that does say who it is, over TLS, passes after the trust flow
    ipps.set_identity(UUID, SERIAL);
    e.store.upsert(SavedPrinter { name: "laser".into(), uri: raw.uri(), snmp: false, ..Default::default() }).unwrap();
    e.store.update_alt("laser", |x| *x = entry(true)).unwrap();
    upgrade::switch(&e.ctx, "laser", &ipps.uri()).unwrap();
}

/// Two checks overlap: the one of the start (no discovery yet) is slow, the one asked for with
/// discovery's answers stores its result meanwhile. The slow one must not take its place: a switch
/// goes by the stored identity.
#[test]
fn a_slow_check_without_hints_does_not_replace_the_result_of_one_that_knew_more() {
    axross_printer_core::use_english_for_tests();
    let e = env("overlap");
    let raw = Fake9100::start();
    let ipps = FakeIpp::start(true);
    ipps.set_identity(UUID, SERIAL);
    e.save("laser", &raw.uri(), |p| p.language = Some(axross_printer_core::Language::Pclxl));
    let o = opts(ports(&[ipps.port], closed_port(), raw.port, closed_port()));
    let with_hints = UpgradeOpts { hints: vec![hint(UUID, &[&raw.uri(), &ipps.uri()])], force: true, ..o.clone() };
    // what the better informed check stores
    let known = advise(&e, "laser", &with_hints);
    assert!(known.suggestion.as_ref().is_some_and(|s| s.needs_trust));
    let better = e.store.load_alt("laser").unwrap();
    assert!(!better.uuid.is_empty());
    // the slow one begins (nothing stored yet), and hangs on the printer
    e.store.update_alt("laser", |x| *x = Default::default()).unwrap();
    ipps.set_mode(IppMode::Stall);
    pin(&e, &ipps, CERT1); // (so that it gets past the certificate, to the answer that does not come)
    let (store, ctx, o2) = (Store::at(&e.dir.join("cfg")), e.ctx.clone(), o.clone());
    let slow = std::thread::spawn(move || {
        let spec = resolve(&store, "laser").unwrap();
        upgrade::advise(&spec, &ctx, &o2).unwrap()
    });
    std::thread::sleep(Duration::from_millis(1200));
    assert!(!slow.is_finished(), "it is to overlap");
    let mut now = better.clone();
    now.checked = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let stored = now.clone();
    e.store.update_alt("laser", move |x| *x = now).unwrap();
    let adv = slow.join().unwrap();
    assert_eq!(e.store.load_alt("laser").unwrap(), stored, "the better result stays");
    assert!(adv.suggestion.is_some(), "and is what the slow check answers with");
    // a check asked for on purpose always replaces
    ipps.set_mode(IppMode::Normal);
    advise(&e, "laser", &UpgradeOpts { force: true, ..o });
    assert_ne!(e.store.load_alt("laser").unwrap(), stored);
}
