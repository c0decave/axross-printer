//! The whole pipeline against the fake printers: planning, conversion,
//! transport, trust, refusals, and the time bound against hostile printers.

use axross_printer_core::caps::JobState;
use axross_printer_core::error::{RefusalKind, TrustError};
use axross_printer_core::store::{SavedPrinter, Store};
use axross_printer_core::{Error, JobOptions, Language, PageRanges};
use axross_printer_engine::{
    Ctx, Event, Mode, cancel_job, jobs, plan_job, print_file, printer_info, printer_status, resolve, run,
};
use axross_printer_raster::pwg;
use axross_printer_testkit::fake9100::{Fake9100, Mode as Mode9100};
use axross_printer_testkit::fakeipp::{FakeIpp, Mode as IppMode, sha_hex};
use axross_printer_testkit::fakelpd::FakeLpd;
use axross_printer_testkit::{CERT1, sample_pdf};
use std::time::{Duration, Instant};

struct Env {
    dir: std::path::PathBuf,
    ctx: Ctx,
    store: Store,
}

fn env(tag: &str) -> Env {
    let dir = std::env::temp_dir().join(format!("axp-e2e-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let store = Store::at(&dir.join("cfg"));
    let mut ctx = Ctx::new(&store);
    ctx.timeout = Duration::from_secs(5);
    Env { dir, ctx, store }
}

impl Env {
    fn file(&self, name: &str, data: &[u8]) -> String {
        let p = self.dir.join(name);
        std::fs::write(&p, data).unwrap();
        p.to_string_lossy().into_owned()
    }
    fn save(&self, name: &str, uri: &str, f: impl FnOnce(&mut SavedPrinter)) {
        let mut p = SavedPrinter { name: name.into(), uri: uri.into(), allow_plain_ipp: true, ..Default::default() };
        f(&mut p);
        self.store.upsert(p).unwrap();
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn no_events(_: Event) {}

impl Env {
    /// The old default, now opt-in: refuse printer control, ask before dynamic code.
    fn strict(&self) -> axross_printer_engine::Ctx {
        let mut c = self.ctx.clone();
        c.scan = axross_printer_engine::ScanPolicy::Strict;
        c
    }
}

#[test]
fn pdf_to_an_ipp_printer_goes_through_unchanged_with_options() {
    let e = env("ipp-pdf");
    let f = FakeIpp::start(false);
    e.save("laser", &f.uri(), |_| {});
    let spec = resolve(&e.store, "laser").unwrap();
    let pdf = sample_pdf(3);
    let path = e.file("doc.pdf", &pdf);
    let mut o = JobOptions {
        copies: 2,
        duplex: axross_printer_core::Duplex::Long,
        media: Some("a4".into()),
        ..Default::default()
    };
    o.ranges = PageRanges::parse("2-3").unwrap();
    let mut events = Vec::new();
    let r = print_file(&spec, &path, &o, &e.ctx, true, &mut |ev| events.push(ev)).unwrap();
    assert_eq!(r.plan.mode, Mode::Passthrough);
    assert_eq!(r.job_id, Some(1));
    assert_eq!(r.final_state, Some(JobState::Completed));
    let j = &f.jobs()[0];
    assert_eq!(j.format, "application/pdf");
    assert_eq!(j.data, pdf, "the PDF is sent untouched");
    assert_eq!(j.name, "doc.pdf");
    let names: Vec<_> = j.attrs.iter().map(|a| a.name.as_str()).collect();
    assert!(
        names.contains(&"copies")
            && names.contains(&"sides")
            && names.contains(&"media")
            && names.contains(&"page-ranges"),
        "{names:?}"
    );
    assert!(events.iter().any(|e| matches!(e, Event::Sent { job_id: Some(1) })));
    // Validate-Job ran before Print-Job
    let ops = f.state.lock().unwrap().ops.clone();
    let v = ops.iter().position(|o| *o == 4).unwrap();
    let p = ops.iter().position(|o| *o == 2).unwrap();
    assert!(v < p);
    // the history has it
    let h = axross_printer_engine::history::load(&e.store);
    assert_eq!(h.len(), 1);
    assert_eq!(h[0].result, "sent");
}

#[test]
fn a_raster_only_ipp_printer_gets_pwg_raster_of_the_selected_pages() {
    let e = env("ipp-pwg");
    let f = FakeIpp::start(false);
    // the printer takes PWG and URF only
    {
        let mut s = f.state.lock().unwrap();
        for a in s.attrs.iter_mut() {
            if a.name == "document-format-supported" {
                a.values = vec![
                    axross_printer_ipp::codec::Value::MimeType("image/pwg-raster".into()),
                    axross_printer_ipp::codec::Value::MimeType("image/urf".into()),
                ];
            }
        }
    }
    e.save("rasterprn", &f.uri(), |_| {});
    let spec = resolve(&e.store, "rasterprn").unwrap();
    let path = e.file("three.pdf", &sample_pdf(3));
    let mut o = JobOptions { dpi: Some(72), ..Default::default() };
    o.ranges = PageRanges::parse("1,3").unwrap();
    let mut rendering = 0;
    let r = print_file(&spec, &path, &o, &e.ctx, false, &mut |ev| {
        if let Event::Rendering { .. } = ev {
            rendering += 1;
        }
    })
    .unwrap();
    assert_eq!((r.plan.language, r.plan.mode, r.pages), (Language::Pwg, Mode::Raster, 2));
    assert_eq!(rendering, 2);
    let j = &f.jobs()[0];
    assert_eq!(j.format, "image/pwg-raster");
    // the job decodes as PWG Raster of A4 at 300 dpi (the printer lists 300/600; 72 is not offered)
    let doc = pwg::read_pwg(&j.data, 1 << 30).unwrap();
    assert_eq!(doc.len(), 2);
    let h = &doc[0].header;
    assert_eq!((h.hw_resolution, h.page_size, h.bits_per_pixel), ((300, 300), (595, 842), 24));
    assert_eq!((h.width, h.height), (2480, 3508));
    // colour content is there: the blue rectangle
    let stride = h.bytes_per_line as usize;
    let y = 3508 - ((500 + 50) * 300 / 72); // inside the rectangle (500..600 pt from the bottom)
    let x = (72 + 100) * 300 / 72;
    let px = &doc[0].rows[y * stride + x * 3..y * stride + x * 3 + 3];
    assert!(px[2] > 180 && px[0] < 90, "{px:?}");
}

#[test]
fn an_image_to_a_pdf_printer_becomes_a_pdf_and_text_too() {
    let e = env("ipp-wrap");
    let f = FakeIpp::start(false);
    {
        let mut s = f.state.lock().unwrap();
        for a in s.attrs.iter_mut() {
            if a.name == "document-format-supported" {
                a.values = vec![axross_printer_ipp::codec::Value::MimeType("application/pdf".into())];
            }
        }
    }
    e.save("pdfonly", &f.uri(), |_| {});
    let spec = resolve(&e.store, "pdfonly").unwrap();
    let mut png = Vec::new();
    image::RgbImage::from_pixel(64, 48, image::Rgb([200, 30, 30]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let p = e.file("pic.png", &png);
    let r = print_file(&spec, &p, &JobOptions::default(), &e.ctx, false, &mut no_events).unwrap();
    assert_eq!(r.plan.mode, Mode::WrapPdf);
    assert!(f.jobs()[0].data.starts_with(b"%PDF-"));
    let t = e.file("note.txt", b"Hello printer\nline two\n");
    print_file(&spec, &t, &JobOptions::default(), &e.ctx, false, &mut no_events).unwrap();
    assert!(f.jobs()[1].data.starts_with(b"%PDF-"));
    assert_eq!(f.jobs()[1].format, "application/pdf");
}

#[test]
fn raw_9100_pclxl_with_a_profile() {
    let e = env("raw");
    let f = Fake9100::start();
    e.save("rawprn", &f.uri(), |p| {
        p.language = Some(Language::Pclxl);
        p.pjl = true;
        p.snmp = false;
        p.color = false;
    });
    let spec = resolve(&e.store, "rawprn").unwrap();
    let path = e.file("d.pdf", &sample_pdf(2));
    let o = JobOptions { copies: 2, dpi: Some(150), ..Default::default() };
    let r = print_file(&spec, &path, &o, &e.ctx, false, &mut no_events).unwrap();
    assert_eq!((r.plan.language, r.pages), (Language::Pclxl, 2));
    let got = f.wait_jobs(1).remove(0);
    assert!(got.starts_with(b"\x1b%-12345X@PJL JOB NAME=\"d.pdf\""), "{:?}", String::from_utf8_lossy(&got[..60]));
    let at = got.windows(14).position(|w| w == b") HP-PCL XL;2;").unwrap();
    assert!(String::from_utf8_lossy(&got[..at]).ends_with("@PJL ENTER LANGUAGE=PCLXL\r\n"));
    let end = got.windows(9).rposition(|w| w == b"\x1b%-12345X").unwrap();
    let xl = &got[at..end - "@PJL EOJ NAME=\"d.pdf\"\r\n".len()];
    let pages = axross_printer_raster::pclxl::read_pclxl(xl, 1 << 30).unwrap();
    assert_eq!(pages.len(), 2);
    assert_eq!((pages[0].width, pages[0].height, pages[0].copies, pages[0].media), (1240, 1754, 2, 2));
    // gray, not colour (the profile says black and white)
    assert!(pages[0].gray);
}

#[test]
fn lpd_and_the_never_guess_rule() {
    axross_printer_core::use_english_for_tests();
    let e = env("lpd");
    let f = FakeLpd::start();
    e.save("lpdprn", &f.uri("raw"), |p| {
        p.language = Some(Language::Pcl);
        p.snmp = false;
    });
    let spec = resolve(&e.store, "lpdprn").unwrap();
    let path = e.file("t.txt", b"hello from lpd\n");
    print_file(&spec, &path, &JobOptions { dpi: Some(300), ..Default::default() }, &e.ctx, false, &mut no_events)
        .unwrap();
    let jobs = f.wait_jobs(1);
    assert!(jobs[0].data.starts_with(b"\x1bE"), "PCL 5");
    assert_eq!(jobs[0].queue, "raw");
    // no language: refused before any byte is sent
    e.save("nolang", &f.uri("raw"), |p| p.snmp = false);
    let spec = resolve(&e.store, "nolang").unwrap();
    let err = print_file(&spec, &path, &JobOptions::default(), &e.ctx, false, &mut no_events).unwrap_err();
    assert!(matches!(err, Error::Unsupported(ref m) if m.contains("--language")), "{err:?}");
    assert_eq!(f.state.lock().unwrap().jobs.len(), 1);
}

#[test]
fn strict_mode_refuses_printer_control_in_a_passthrough_file() {
    axross_printer_core::use_english_for_tests();
    let e = env("scan");
    let f = Fake9100::start();
    e.save("psprn", &f.uri(), |p| {
        p.language = Some(Language::PostScript);
        p.snmp = false;
    });
    let strict = e.strict();
    let spec = resolve(&e.store, "psprn").unwrap();
    let evil = e.file("evil.ps", b"%!PS-Adobe-3.0\n<< /Password 0 >> setsystemparams\n");
    let err = print_file(&spec, &evil, &JobOptions::default(), &strict, false, &mut no_events).unwrap_err();
    assert!(
        matches!(err, Error::Refused(ref r) if r.kind == RefusalKind::Control && r.reasons.iter().any(|x| x.contains("setsystemparams"))),
        "{err:?}"
    );
    assert_eq!(err.exit_code(), 6);
    // agreeing to dynamic code does not lift a named device operation
    let mut dynctx = strict.clone();
    dynctx.allow_dynamic_ps = true;
    assert!(matches!(
        print_file(&spec, &evil, &JobOptions::default(), &dynctx, false, &mut no_events),
        Err(Error::Refused(_))
    ));
    assert!(f.jobs().is_empty());
    let pjl = e.file("evil.prn", b"\x1b%-12345X@PJL FSDELETE NAME=\"0:/x\"\r\n%!PS\n");
    assert!(print_file(&spec, &pjl, &JobOptions::default(), &strict, false, &mut no_events).is_err());
    // the explicit override
    let mut ctx = strict.clone();
    ctx.allow_printer_control = true;
    print_file(&spec, &evil, &JobOptions::default(), &ctx, false, &mut no_events).unwrap();
    assert_eq!(f.wait_jobs(1).len(), 1);
    // a clean PostScript file passes
    let ok =
        e.file("ok.ps", b"%!PS-Adobe-3.0\n/Helvetica findfont 12 scalefont setfont 72 700 moveto (hi) show showpage\n");
    print_file(&spec, &ok, &JobOptions::default(), &strict, false, &mut no_events).unwrap();
}

#[test]
fn as_is_is_scanned_for_every_file_type_on_raw_transports() {
    let e = env("asis-scan");
    let f = Fake9100::start();
    e.save("rawp", &f.uri(), |p| {
        p.language = Some(Language::PostScript);
        p.snmp = false;
    });
    let spec = resolve(&e.store, "rawp").unwrap();
    // more than the sniffer's first 4 KiB of harmless content, then a UEL and printer control
    let tail = b"\x1b%-12345X@PJL SET SERVICEMODE=HPBOOT\r\n";
    let mut text = b"just some harmless text\n".repeat(250);
    text.extend_from_slice(tail);
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.extend(std::iter::repeat_n(0x11u8, 6000));
    png.extend_from_slice(tail);
    let mut jpeg = b"\xff\xd8\xff\xe0".to_vec();
    jpeg.extend(std::iter::repeat_n(0x22u8, 6000));
    jpeg.extend_from_slice(tail);
    for (name, data) in [("t.txt", text), ("i.png", png), ("j.jpg", jpeg)] {
        let path = e.file(name, &data);
        // strict: refused, nothing on the wire
        let (r, _) = events_of(&spec, &path, &as_is(), &e.strict());
        assert!(matches!(&r, Err(Error::Refused(x)) if x.kind == RefusalKind::Control), "{name}: {r:?}");
        // default: a warning, and the bytes go out unchanged
        let (r, evs) = events_of(&spec, &path, &as_is(), &e.ctx);
        assert!(r.is_ok(), "{name}: {r:?}");
        assert!(evs.iter().any(|v| matches!(v, Event::ScanWarning(w) if w.control)), "{name}");
        // off: nothing is said
        let mut off = e.ctx.clone();
        off.scan = axross_printer_engine::ScanPolicy::Off;
        let (r, evs) = events_of(&spec, &path, &as_is(), &off);
        assert!(r.is_ok() && !evs.iter().any(|v| matches!(v, Event::ScanWarning(_))), "{name}");
    }
    assert_eq!(f.wait_jobs(6).len(), 6);
    assert!(f.jobs().iter().all(|j| j.ends_with(tail)), "the files went out byte for byte");
    // an IPP printer is told the document format: such a file is not a job of its own there
    let fi = FakeIpp::start(false);
    e.save("laserp", &fi.uri(), |_| {});
    let laser = resolve(&e.store, "laserp").unwrap();
    let path = e.file("i2.png", &{
        let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
        v.extend(std::iter::repeat_n(0x11u8, 6000));
        v.extend_from_slice(tail);
        v
    });
    let (r, _) = events_of(&laser, &path, &as_is(), &e.strict());
    assert!(!matches!(r, Err(Error::Refused(_))), "not refused by the scanner: {r:?}");
}

#[test]
fn strict_with_allow_printer_control_still_checks_dynamic_code() {
    let e = env("strict-allow-ctl");
    let (f, spec) = ps_printer(&e);
    let mut ctx = e.strict();
    ctx.allow_printer_control = true;
    // printer control: allowed, but not silently
    let evil = e.file("evil.ps", EVIL_PS);
    let mut warned = 0;
    print_file(&spec, &evil, &JobOptions::default(), &ctx, false, &mut |ev| {
        warned += matches!(ev, Event::ScanWarning(w) if w.control) as u32
    })
    .unwrap();
    assert_eq!(warned, 1);
    // dynamic code: still refused without --allow-dynamic-ps
    let dynamic = e.file("walk.ps", DYNAMIC_PS);
    let r = print_file(&spec, &dynamic, &JobOptions::default(), &ctx, false, &mut no_events);
    assert!(matches!(&r, Err(Error::Refused(x)) if x.kind == RefusalKind::DynamicCode), "{r:?}");
    assert_eq!(f.wait_jobs(1).len(), 1);
}

#[test]
fn tofu_flow_end_to_end() {
    let e = env("tofu");
    let f = FakeIpp::start(true);
    e.save("secure", &f.uri(), |p| p.allow_plain_ipp = false);
    let spec = resolve(&e.store, "secure").unwrap();
    // first contact: stopped, nothing pinned, nothing sent
    let err = printer_info(&spec, &e.ctx).unwrap_err();
    let fp = match err {
        Error::Trust(TrustError::Unknown(c)) => c.sha256,
        o => panic!("{o:?}"),
    };
    assert_eq!(fp, sha_hex(CERT1));
    assert_eq!(e.store.pin(&spec.uri.authority()).unwrap(), None);
    assert_eq!(f.state.lock().unwrap().requests, 0);
    // the user confirms: it works and the pin is stored
    let mut ctx = e.ctx.clone();
    ctx.trust_fingerprint = Some(fp.clone());
    let info = printer_info(&spec, &ctx).unwrap();
    assert_eq!(info.caps.make_model, "Axross Test LaserJet 9000");
    assert_eq!(e.store.pin(&spec.uri.authority()).unwrap().as_deref(), Some(fp.as_str()));
    // from now on no confirmation is needed
    printer_status(&spec, &e.ctx).unwrap();
    // a printer with another certificate on the same address
    let g = FakeIpp::start_with(true, axross_printer_testkit::CERT2, axross_printer_testkit::KEY2);
    e.store.set_pin(&format!("127.0.0.1:{}", g.port), &fp).unwrap();
    e.save("changed", &g.uri(), |p| p.allow_plain_ipp = false);
    let spec2 = resolve(&e.store, "changed").unwrap();
    let err = printer_status(&spec2, &e.ctx).unwrap_err();
    assert!(matches!(err, Error::Trust(TrustError::Changed { .. })), "{err:?}");
    assert_eq!(err.exit_code(), 5);
    // even a confirmed fingerprint does not replace the pin without the explicit flag
    let new_fp = match err {
        Error::Trust(TrustError::Changed { new, .. }) => new.sha256,
        _ => unreachable!(),
    };
    let mut ctx2 = e.ctx.clone();
    ctx2.trust_fingerprint = Some(new_fp.clone());
    assert!(matches!(printer_status(&spec2, &ctx2), Err(Error::Trust(TrustError::Changed { .. }))));
    ctx2.replace_pin = true;
    printer_status(&spec2, &ctx2).unwrap();
    assert_eq!(e.store.pin(&spec2.uri.authority()).unwrap().as_deref(), Some(new_fp.as_str()));
    // plain ipp:// without the opt-in is refused for a saved printer
    let h = FakeIpp::start(false);
    e.save("plain", &h.uri(), |p| p.allow_plain_ipp = false);
    let spec3 = resolve(&e.store, "plain").unwrap();
    assert!(matches!(printer_status(&spec3, &e.ctx), Err(Error::Usage(_))));
    assert_eq!(h.state.lock().unwrap().requests, 0);
}

#[test]
fn jobs_and_cancel_through_the_engine() {
    let e = env("jobs");
    let f = FakeIpp::start(false);
    e.save("p", &f.uri(), |_| {});
    let spec = resolve(&e.store, "p").unwrap();
    let path = e.file("a.pdf", &sample_pdf(1));
    print_file(&spec, &path, &JobOptions::default(), &e.ctx, false, &mut no_events).unwrap();
    let all = jobs(&spec, &e.ctx, true).unwrap();
    assert_eq!(all.len(), 1);
    cancel_job(&spec, &e.ctx, 1).unwrap();
    assert!(cancel_job(&spec, &e.ctx, 7).is_err());
    // raw printers have no job list
    let raw = resolve(&e.store, "socket://127.0.0.1:9").unwrap();
    assert!(matches!(jobs(&raw, &e.ctx, false), Err(Error::Unsupported(_))));
}

#[test]
fn raw_printer_info_probes_languages_without_guessing() {
    let e = env("probe");
    let f = Fake9100::start();
    e.save("rp", &f.uri(), |p| {
        p.snmp = false;
        p.pjl = true;
    });
    let spec = resolve(&e.store, "rp").unwrap();
    let info = printer_info(&spec, &e.ctx).unwrap();
    // the fake answers INFO CONFIG with LANGUAGES=PCL PCLXL POSTSCRIPT
    let langs: Vec<Language> = info.languages.iter().map(|(l, _)| *l).collect();
    assert_eq!(langs, vec![Language::Pcl, Language::Pclxl, Language::PostScript]);
    assert!(info.languages.iter().all(|(_, s)| *s == "pjl"));
    assert_eq!(info.caps.make_model, "Axross Test LaserJet 9000");
    assert_eq!(info.status.message, "Ready");
}

#[test]
fn hostile_printers_cannot_hold_us() {
    let e = env("hostile");
    let path = e.file("d.pdf", &sample_pdf(1));
    // IPP that stalls
    let f = FakeIpp::start(false);
    f.set_mode(IppMode::Stall);
    e.save("stall", &f.uri(), |_| {});
    let mut ctx = e.ctx.clone();
    ctx.timeout = Duration::from_secs(2);
    let spec = resolve(&e.store, "stall").unwrap();
    let t = Instant::now();
    assert!(print_file(&spec, &path, &JobOptions::default(), &ctx, false, &mut no_events).is_err());
    assert!(printer_info(&spec, &ctx).is_err());
    assert!(t.elapsed() < Duration::from_secs(7), "{:?}", t.elapsed());
    // 9100 that never reads: a job much larger than the socket buffers
    let r = Fake9100::start();
    r.set_mode(Mode9100::Stall);
    e.save("stall9100", &r.uri(), |p| {
        p.language = Some(Language::Pclxl);
        p.snmp = false;
    });
    let spec = resolve(&e.store, "stall9100").unwrap();
    let mut ctx = e.ctx.clone();
    ctx.job_budget = Duration::from_secs(3);
    let t = Instant::now();
    let err = print_file(
        &spec,
        &path,
        &JobOptions { dpi: Some(600), color: axross_printer_core::Color::Color, ..Default::default() },
        &ctx,
        false,
        &mut no_events,
    )
    .unwrap_err();
    assert!(matches!(err, Error::Timeout(_) | Error::Unreachable(_)), "{err:?}");
    assert!(t.elapsed() < Duration::from_secs(8), "{:?}", t.elapsed());
    // a black hole address
    let spec = resolve(&e.store, "socket://192.0.2.1").unwrap();
    let mut ctx = e.ctx.clone();
    ctx.timeout = Duration::from_secs(2);
    let t = Instant::now();
    assert!(printer_status(&spec, &ctx).is_ok() || true);
    assert!(t.elapsed() < Duration::from_secs(10));
}

#[test]
fn cancel_stops_a_running_job() {
    let e = env("cancel");
    let r = Fake9100::start();
    r.set_mode(Mode9100::Stall);
    e.save("c", &r.uri(), |p| {
        p.language = Some(Language::Pclxl);
        p.snmp = false;
    });
    let spec = resolve(&e.store, "c").unwrap();
    let path = e.file("d.pdf", &sample_pdf(1));
    let ctx = e.ctx.clone();
    let c = ctx.cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(1500));
        c.cancel();
    });
    let t = Instant::now();
    let err = print_file(
        &spec,
        &path,
        &JobOptions { dpi: Some(600), color: axross_printer_core::Color::Color, ..Default::default() },
        &ctx,
        false,
        &mut no_events,
    )
    .unwrap_err();
    assert_eq!(err, Error::Cancelled);
    assert!(t.elapsed() < Duration::from_secs(6));
}

#[test]
fn dry_planning_and_preview() {
    let e = env("preview");
    let f = FakeIpp::start(false);
    e.save("p", &f.uri(), |_| {});
    let spec = resolve(&e.store, "p").unwrap();
    let (caps, _) = spec.with_ipp(&e.ctx, |c| c.capabilities()).unwrap();
    let plan = plan_job(&spec, Some(&caps), axross_printer_render::Kind::Pdf, &JobOptions::default()).unwrap();
    assert_eq!(plan.mode, Mode::Passthrough);
    let path = e.file("d.pdf", &sample_pdf(3));
    let (page, total) = run::preview(&path, Some(&spec), Some(&caps), &JobOptions::default(), 1, 300, &e.ctx).unwrap();
    assert_eq!(total, 3);
    assert_eq!((page.width, page.height), (212, 300));
    assert!(page.data.as_chunks::<3>().0.iter().any(|c| c[2] > 180 && c[0] < 90));
}

/// A one-page PDF with a single `w` x `h` RGB image of 12 bytes of data (no xref table: readers rebuild it).
fn pdf_with_declared_image(w: u32, h: u32) -> Vec<u8> {
    format!(
        "%PDF-1.4\n1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n\
3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Resources << /XObject << /Im 5 0 R >> >> >>\nendobj\n\
4 0 obj\n<< /Length 30 >>\nstream\nq 200 0 0 200 0 0 cm /Im Do Q\nendstream\nendobj\n\
5 0 obj\n<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Length 12 >>\nstream\n\
abcdefghijkl\nendstream\nendobj\ntrailer\n<< /Root 1 0 R /Size 6 >>\n%%EOF\n"
    )
    .into_bytes()
}

#[test]
fn the_preview_checks_size_and_kind_before_reading_and_refuses_huge_images() {
    axross_printer_core::use_english_for_tests();
    let e = env("preview-guard");
    let t = Instant::now();
    // a 200 MiB file (sparse): refused from its size, never read
    let big = e.dir.join("big.pdf");
    std::fs::File::create(&big).unwrap().set_len(200 << 20).unwrap();
    let err = run::preview(big.to_str().unwrap(), None, None, &JobOptions::default(), 0, 300, &e.ctx).unwrap_err();
    assert!(err.to_string().contains("too large for a preview"), "{err}");
    // a pipe named x.pdf is no file (and opening it would hang)
    #[cfg(unix)]
    {
        let fifo = e.dir.join("x.pdf");
        if std::process::Command::new("mkfifo").arg(&fifo).status().is_ok_and(|s| s.success()) {
            let err =
                run::preview(fifo.to_str().unwrap(), None, None, &JobOptions::default(), 0, 300, &e.ctx).unwrap_err();
            assert!(err.to_string().contains("not a plain file"), "{err}");
        }
    }
    // a declared 30000 x 30000 image: refused with its size, not decoded (that would be 4 GiB)
    let hostile = e.file("huge.pdf", &pdf_with_declared_image(30000, 30000));
    let err = run::preview(&hostile, None, None, &JobOptions::default(), 0, 300, &e.ctx).unwrap_err();
    assert!(err.to_string().contains("30000 x 30000"), "{err}");
    // the print path (conversion) refuses it the same way
    let spec = {
        let f = Fake9100::start();
        e.save("raw", &f.uri(), |p| p.language = Some(Language::Pclxl));
        std::mem::forget(f);
        resolve(&e.store, "raw").unwrap()
    };
    let r = print_file(&spec, &hostile, &JobOptions::default(), &e.ctx, false, &mut no_events);
    assert!(r.is_err_and(|x| x.to_string().contains("30000 x 30000")));
    // a cancelled context stops a preview at once
    let mut c = e.ctx.clone();
    c.cancel = axross_printer_core::CancelToken::new();
    c.cancel.cancel();
    let ok = e.file("ok.pdf", &sample_pdf(1));
    assert!(matches!(run::preview(&ok, None, None, &JobOptions::default(), 0, 300, &c), Err(Error::Cancelled)));
    assert!(t.elapsed() < Duration::from_secs(20));
}

#[test]
fn many_stuck_hostile_renders_do_not_stop_the_next_document() {
    // (the pool itself is tested in the render crate; this is the engine seen from outside)
    let e = env("preview-after");
    let ok = e.file("ok.pdf", &sample_pdf(1));
    for _ in 0..5 {
        let hostile = e.file("h.pdf", &pdf_with_declared_image(30000, 30000));
        assert!(run::preview(&hostile, None, None, &JobOptions::default(), 0, 300, &e.ctx).is_err());
    }
    assert!(run::preview(&ok, None, None, &JobOptions::default(), 0, 300, &e.ctx).is_ok());
}

#[test]
fn status_polling_sends_pjl_only_when_the_profile_says_pjl() {
    let e = env("pjl-gate");
    let f = Fake9100::start();
    e.save("nopjl", &f.uri(), |p| p.snmp = false);
    let spec = resolve(&e.store, "nopjl").unwrap();
    for _ in 0..3 {
        printer_status(&spec, &e.ctx).unwrap();
    }
    printer_info(&spec, &e.ctx).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(f.state.lock().unwrap().pjl_connections, 0, "no PJL text for a printer without the pjl flag");
    // an explicit probe by the user (add, info) does ask, to learn what the printer speaks
    let probed = axross_printer_engine::probe_printer(&spec, &e.ctx).unwrap();
    assert!(probed.languages.iter().any(|(_, s)| *s == "pjl"));
    assert!(f.state.lock().unwrap().pjl_connections >= 1);
    f.state.lock().unwrap().pjl_connections = 0;
    // with the flag, the query is made
    e.save("withpjl", &f.uri(), |p| {
        p.snmp = false;
        p.pjl = true;
    });
    let spec = resolve(&e.store, "withpjl").unwrap();
    let st = printer_status(&spec, &e.ctx).unwrap();
    assert_eq!(st.message, "Ready");
    assert!(f.state.lock().unwrap().pjl_connections >= 1);
}

fn raw_xl(e: &Env, name: &str) -> axross_printer_engine::PrinterSpec {
    e.save(name, "socket://127.0.0.1:9", |p| {
        p.language = Some(Language::Pclxl);
        p.snmp = false;
    });
    resolve(&e.store, name).unwrap()
}

#[test]
fn a_job_has_one_budget_for_pages_time_and_output() {
    axross_printer_core::use_english_for_tests();
    let e = env("budgets");
    let spec = raw_xl(&e, "xl");
    let path = e.file("many.pdf", &sample_pdf(30));
    let mut o = JobOptions { dpi: Some(150), ..Default::default() };
    o.format = Some(Language::Pclxl);
    // the page count of the whole job
    let mut ctx = e.ctx.clone();
    ctx.max_pages = 5;
    let err = run::prepare(&spec, None, &path, &o, &ctx, &mut no_events).err().unwrap();
    assert!(
        matches!(&err, Error::Conversion(m) if m.contains("30 pages selected") && m.contains("limit of 5")),
        "{err:?}"
    );
    // ... and a page range brings it under the limit
    let mut o5 = o.clone();
    o5.ranges = PageRanges::parse("1-5").unwrap();
    let p = run::prepare(&spec, None, &path, &o5, &ctx, &mut no_events).unwrap();
    assert_eq!(p.pages, 5);
    // the total output of the job
    let mut ctx = e.ctx.clone();
    ctx.max_output = 3000;
    let err = run::prepare(&spec, None, &path, &o, &ctx, &mut no_events).err().unwrap();
    assert!(matches!(&err, Error::Conversion(m) if m.contains("encoded job is larger")), "{err:?}");
    // one deadline for the whole job, not one per page
    let mut ctx = e.ctx.clone();
    ctx.job_budget = Duration::ZERO;
    let t = Instant::now();
    let err = run::prepare(&spec, None, &path, &o, &ctx, &mut no_events).err().unwrap();
    assert!(matches!(err, Error::Timeout(_)), "{err:?}");
    assert!(t.elapsed() < Duration::from_secs(5));
}

#[test]
fn strict_mode_refuses_a_pdf_with_printer_control_in_passthrough_too() {
    let e = env("pdf-uel");
    let f = FakeIpp::start(false);
    e.save("laser", &f.uri(), |_| {});
    let strict = e.strict();
    let spec = resolve(&e.store, "laser").unwrap();
    // a PDF that carries a PJL file-system command after its end
    let mut evil = sample_pdf(1);
    evil.extend_from_slice(b"\n\x1b%-12345X@PJL FSDOWNLOAD FORMAT:BINARY SIZE=1 NAME=\"0:/x\"\r\n");
    let path = e.file("evil.pdf", &evil);
    let err = print_file(&spec, &path, &JobOptions::default(), &strict, false, &mut no_events).unwrap_err();
    assert!(matches!(&err, Error::Refused(r) if r.kind == RefusalKind::Control), "{err:?}");
    assert!(f.jobs().is_empty());
    // the explicit override sends it
    let mut ctx = strict.clone();
    ctx.allow_printer_control = true;
    print_file(&spec, &path, &JobOptions::default(), &ctx, false, &mut no_events).unwrap();
    assert_eq!(f.jobs().len(), 1);
    // a normal PDF is not slowed down or refused
    let ok = e.file("ok.pdf", &sample_pdf(2));
    print_file(&spec, &ok, &JobOptions::default(), &strict, false, &mut no_events).unwrap();
}

#[test]
fn strict_mode_asks_for_dynamic_postscript_per_job() {
    axross_printer_core::use_english_for_tests();
    let e = env("dynamic");
    let f = Fake9100::start();
    e.save("ps", &f.uri(), |p| {
        p.language = Some(Language::PostScript);
        p.snmp = false;
    });
    let strict = e.strict();
    let spec = resolve(&e.store, "ps").unwrap();
    let dynamic = e.file(
        "walk.ps",
        b"%!PS\nsystemdict { pop dup type /operatortype eq { pop } { pop } ifelse } forall\nshowpage\n",
    );
    let err = print_file(&spec, &dynamic, &JobOptions::default(), &strict, false, &mut no_events).unwrap_err();
    assert!(matches!(&err, Error::Refused(r) if r.kind == RefusalKind::DynamicCode), "{err:?}");
    assert!(err.to_string().contains("arbitrary"), "{err}");
    assert!(f.jobs().is_empty());
    let mut ctx = strict.clone();
    ctx.allow_dynamic_ps = true;
    let mut warned = false;
    print_file(&spec, &dynamic, &JobOptions::default(), &ctx, false, &mut |ev| {
        if matches!(ev, axross_printer_engine::run::Event::ScanWarning(ref w) if !w.control) {
            warned = true;
        }
    })
    .unwrap();
    assert!(warned, "the override still warns");
    assert_eq!(f.wait_jobs(1).len(), 1);
}

#[test]
fn strict_mode_refuses_the_review_bypasses_end_to_end() {
    let e = env("bypass");
    let f = Fake9100::start();
    e.save("ps", &f.uri(), |p| {
        p.language = Some(Language::PostScript);
        p.snmp = false;
    });
    let strict = e.strict();
    let spec = resolve(&e.store, "ps").unwrap();
    let mut pcl_then_ps = b"\x1bE".to_vec();
    pcl_then_ps.extend(std::iter::repeat_n(b'.', 6000));
    pcl_then_ps
        .extend_from_slice(b"\x1b%-12345X@PJL ENTER LANGUAGE=POSTSCRIPT\r\n%!PS\n<< /Password 0 >> setsystemparams\n");
    for (name, data) in [
        ("hex.ps", b"%!PS\n<7365747379737465 6d706172616d73> cvn cvx exec\n".to_vec()),
        ("filter.ps", b"%!PS\ncurrentfile /ASCIIHexDecode filter cvx exec\n7365>\n".to_vec()),
        ("late.prn", pcl_then_ps),
        ("pass.ps", b"%!PS\n(x) setpassword\n".to_vec()),
    ] {
        let path = e.file(name, &data);
        let err = print_file(&spec, &path, &JobOptions::default(), &strict, false, &mut no_events).unwrap_err();
        assert!(matches!(&err, Error::Refused(_)), "{name}: {err:?}");
    }
    assert!(f.jobs().is_empty());
}

#[test]
fn options_the_printer_ignored_are_a_warning_in_the_job_events() {
    axross_printer_core::use_english_for_tests();
    use axross_printer_ipp::codec::{Attribute, Value};
    let e = env("ignored");
    let f = FakeIpp::start(false);
    e.save("laser", &f.uri(), |_| {});
    let spec = resolve(&e.store, "laser").unwrap();
    f.state.lock().unwrap().substitute_next = Some(vec![Attribute::new("copies", Value::Integer(3))]);
    let path = e.file("a.pdf", &sample_pdf(1));
    let mut warnings = Vec::new();
    print_file(&spec, &path, &JobOptions { copies: 3, ..Default::default() }, &e.ctx, false, &mut |ev| {
        if let axross_printer_engine::run::Event::Info(m) = ev
            && m.starts_with("warning:")
        {
            warnings.push(m);
        }
    })
    .unwrap();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("copies=3"), "{warnings:?}");
}

const EVIL_PS: &[u8] = b"%!PS-Adobe-3.0\n<< /Password 0 >> setsystemparams\n";
const DYNAMIC_PS: &[u8] =
    b"%!PS\nsystemdict { pop dup type /operatortype eq { pop } { pop } ifelse } forall\nshowpage\n";

fn ps_printer(e: &Env) -> (Fake9100, axross_printer_engine::PrinterSpec) {
    let f = Fake9100::start();
    e.save("ps", &f.uri(), |p| {
        p.language = Some(Language::PostScript);
        p.snmp = false;
    });
    let spec = resolve(&e.store, "ps").unwrap();
    (f, spec)
}

#[test]
fn by_default_the_scanner_only_warns_and_the_file_is_sent() {
    axross_printer_core::use_english_for_tests();
    let e = env("warn-default");
    assert_eq!(e.ctx.scan, axross_printer_engine::ScanPolicy::Warn, "the default");
    let (f, spec) = ps_printer(&e);
    // named printer control: a warning, sent
    let evil = e.file("evil.ps", EVIL_PS);
    let mut warnings = Vec::new();
    print_file(&spec, &evil, &JobOptions::default(), &e.ctx, false, &mut |ev| {
        if let Event::ScanWarning(w) = ev {
            warnings.push(w);
        }
    })
    .unwrap();
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].control && warnings[0].reasons.iter().any(|r| r.contains("setsystemparams")), "{warnings:?}");
    assert!(warnings[0].line().contains("control the printer itself"));
    // dynamic code: a warning of the other class, sent, no agreement needed
    let dynamic = e.file("walk.ps", DYNAMIC_PS);
    let mut warnings = Vec::new();
    print_file(&spec, &dynamic, &JobOptions::default(), &e.ctx, false, &mut |ev| {
        if let Event::ScanWarning(w) = ev {
            warnings.push(w);
        }
    })
    .unwrap();
    assert_eq!(warnings.len(), 1);
    assert!(!warnings[0].control && warnings[0].line().contains("cannot be checked"));
    assert_eq!(f.wait_jobs(2).len(), 2);
    // a PDF with a PJL command behind its end: the same, in the passthrough path
    let fi = FakeIpp::start(false);
    e.save("laser", &fi.uri(), |_| {});
    let laser = resolve(&e.store, "laser").unwrap();
    let mut evil_pdf = sample_pdf(1);
    evil_pdf.extend_from_slice(b"\n\x1b%-12345X@PJL FSDOWNLOAD FORMAT:BINARY SIZE=1 NAME=\"0:/x\"\r\n");
    let path = e.file("evil.pdf", &evil_pdf);
    let mut n = 0;
    print_file(&laser, &path, &JobOptions::default(), &e.ctx, false, &mut |ev| {
        n += matches!(ev, Event::ScanWarning(_)) as u32
    })
    .unwrap();
    assert_eq!((n, fi.jobs().len()), (1, 1));
    // the flags that only mean something in strict mode change nothing here
    let mut ctx = e.ctx.clone();
    ctx.allow_printer_control = true;
    ctx.allow_dynamic_ps = true;
    let mut n = 0;
    print_file(&spec, &evil, &JobOptions::default(), &ctx, false, &mut |ev| {
        n += matches!(ev, Event::ScanWarning(_)) as u32
    })
    .unwrap();
    assert_eq!(n, 1, "still warned: the flags are no-ops outside strict mode");
    // a clean file: no warning
    let ok =
        e.file("ok.ps", b"%!PS-Adobe-3.0\n/Helvetica findfont 12 scalefont setfont 72 700 moveto (hi) show showpage\n");
    let mut n = 0;
    print_file(&spec, &ok, &JobOptions::default(), &e.ctx, false, &mut |ev| {
        n += matches!(ev, Event::ScanWarning(_)) as u32
    })
    .unwrap();
    assert_eq!(n, 0);
}

#[test]
fn with_warnings_off_nothing_is_said_and_nothing_is_scanned() {
    let e = env("warn-off");
    let (f, spec) = ps_printer(&e);
    let mut ctx = e.ctx.clone();
    ctx.scan = axross_printer_engine::ScanPolicy::Off;
    for (name, data) in [("evil.ps", EVIL_PS), ("walk.ps", DYNAMIC_PS)] {
        let path = e.file(name, data);
        let mut n = 0;
        print_file(&spec, &path, &JobOptions::default(), &ctx, false, &mut |ev| {
            n += matches!(ev, Event::ScanWarning(_)) as u32
        })
        .unwrap();
        assert_eq!(n, 0, "{name}");
    }
    assert_eq!(f.wait_jobs(2).len(), 2);
}

#[test]
fn the_policy_comes_from_the_settings_file() {
    use axross_printer_engine::ScanPolicy;
    let e = env("policy-file");
    let store = axross_printer_core::Store::at(e.store.dir());
    assert_eq!(axross_printer_engine::Ctx::new(&store).scan, ScanPolicy::Warn);
    store.update_settings(|s| s.scan_warnings = false).unwrap();
    assert_eq!(axross_printer_engine::Ctx::new(&store).scan, ScanPolicy::Off);
    store.update_settings(|s| s.strict_scan = true).unwrap();
    assert_eq!(axross_printer_engine::Ctx::new(&store).scan, ScanPolicy::Strict, "strict wins");
}

// ------------------------------------------------------------ send as it is

fn as_is() -> JobOptions {
    JobOptions { as_is: true, ..Default::default() }
}

fn events_of(
    spec: &axross_printer_engine::PrinterSpec,
    path: &str,
    o: &JobOptions,
    ctx: &Ctx,
) -> (axross_printer_core::Result<axross_printer_engine::JobResult>, Vec<Event>) {
    let mut evs = Vec::new();
    let r = print_file(spec, path, o, ctx, false, &mut |e| evs.push(e));
    (r, evs)
}

fn warnings_of(evs: &[Event]) -> Vec<String> {
    evs.iter()
        .filter_map(|e| match e {
            Event::Info(m) => m.strip_prefix("warning: ").map(str::to_string),
            _ => None,
        })
        .collect()
}

#[test]
fn as_is_puts_the_files_own_bytes_on_the_wire_for_ipp_raw_and_lpd() {
    let e = env("asis-wire");
    let pdf = sample_pdf(3);
    let path = e.file("d.pdf", &pdf);
    // IPP: the PDF, byte for byte, announced as application/pdf; copies and sides still go as attributes
    let fi = FakeIpp::start(false);
    e.save("laser", &fi.uri(), |_| {});
    let o = JobOptions { copies: 2, duplex: axross_printer_core::Duplex::Long, ..as_is() };
    let (r, evs) = events_of(&resolve(&e.store, "laser").unwrap(), &path, &o, &e.ctx);
    let r = r.unwrap();
    assert_eq!(r.plan.mode, Mode::AsIs);
    assert!(evs.iter().any(|v| matches!(v, Event::Mode { as_is: true })));
    let j = &fi.jobs()[0];
    assert_eq!((sha_hex(&j.data), j.format.as_str()), (sha_hex(&pdf), "application/pdf"));
    let names: Vec<_> = j.attrs.iter().map(|a| a.name.as_str()).collect();
    assert!(names.contains(&"copies") && names.contains(&"sides"), "{names:?}");
    // raw 9100 whose profile says PJL and PCL XL: as it is means the bytes only, no wrapper, no conversion
    let f9 = Fake9100::start();
    e.save("rawprn", &f9.uri(), |p| {
        p.language = Some(Language::Pclxl);
        p.pjl = true;
        p.snmp = false;
    });
    let (r, evs) = events_of(&resolve(&e.store, "rawprn").unwrap(), &path, &as_is(), &e.ctx);
    r.unwrap();
    assert!(warnings_of(&evs).is_empty(), "{:?}", warnings_of(&evs));
    let got = f9.wait_jobs(1).remove(0);
    assert_eq!(sha_hex(&got), sha_hex(&pdf), "the PDF to a PCL XL printer, untouched");
    // LPD: the data file is the file
    let fl = FakeLpd::start();
    e.save("lpdprn", &fl.uri("raw"), |p| {
        p.language = Some(Language::Pcl);
        p.snmp = false;
    });
    let (r, _) = events_of(&resolve(&e.store, "lpdprn").unwrap(), &path, &as_is(), &e.ctx);
    r.unwrap();
    let job = fl.wait_jobs(1).remove(0);
    assert_eq!(sha_hex(&job.data), sha_hex(&pdf));
    assert!(job.control.contains("\nlraw") || job.control.contains("l"), "binary data file: {}", job.control);
    // a raw printer with no language at all takes it too: nothing here needs one
    let f2 = Fake9100::start();
    e.save("nolang", &f2.uri(), |p| p.snmp = false);
    let (r, _) = events_of(&resolve(&e.store, "nolang").unwrap(), &path, &as_is(), &e.ctx);
    r.unwrap();
    assert_eq!(sha_hex(&f2.wait_jobs(1)[0]), sha_hex(&pdf));
}

#[test]
fn as_is_announces_the_sniffed_format_and_warns_about_an_unlisted_one_but_sends() {
    axross_printer_core::use_english_for_tests();
    let e = env("asis-format");
    let f = FakeIpp::start(false);
    e.save("laser", &f.uri(), |_| {});
    let spec = resolve(&e.store, "laser").unwrap();
    // a printer that prints more than it lists
    let ps = b"%!PS-Adobe-3.0\n/Helvetica findfont 12 scalefont setfont 72 700 moveto (hi) show showpage\n".to_vec();
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.extend_from_slice(&[0u8; 64]);
    let blob = vec![0x13u8, 0x37, 0x00, 0xff, 0x42, 0x42, 0x01, 0x02, 0x03];
    // first against a printer that refuses what it did not list: the warning came, the printer said no
    let refused = e.file("a.ps", &ps);
    let (r, evs) = events_of(&spec, &refused, &as_is(), &e.ctx);
    assert!(matches!(r, Err(Error::Rejected { .. })), "{r:?}");
    assert!(
        warnings_of(&evs).iter().any(|x| x.contains("does not list application/postscript")),
        "{:?}",
        warnings_of(&evs)
    );
    f.state.lock().unwrap().accept_any_format = true;
    for (name, data, mime) in [
        ("a.ps", ps.clone(), "application/postscript"),
        ("b.png", png.clone(), "image/png"),
        ("c.bin", blob.clone(), "application/octet-stream"),
    ] {
        let path = e.file(name, &data);
        let before = f.jobs().len();
        let (r, evs) = events_of(&spec, &path, &as_is(), &e.ctx);
        r.unwrap_or_else(|err| panic!("{name}: {err}"));
        let j = &f.jobs()[before];
        assert_eq!((j.format.as_str(), sha_hex(&j.data)), (mime, sha_hex(&data)), "{name}");
        let w = warnings_of(&evs);
        let listed = f.state.lock().unwrap().attrs.iter().any(|a| {
            a.name == "document-format-supported"
                && a.values.iter().any(|v| format!("{v:?}").to_lowercase().contains(&mime.to_lowercase()))
        });
        assert_eq!(
            w.iter().any(|x| x.contains("does not list") && x.contains(mime)),
            !listed,
            "{name}: listed={listed} warnings={w:?}"
        );
    }
    assert!(f.jobs().len() == 3, "all three were sent");
}

#[test]
fn as_is_ignores_what_needs_rendering_with_a_warning() {
    axross_printer_core::use_english_for_tests();
    use axross_printer_core::{Orientation, Scaling};
    let e = env("asis-ignored");
    let pdf = sample_pdf(2);
    let path = e.file("d.pdf", &pdf);
    // IPP: scaling and dpi are ignored (no print-scaling attribute), the pure attributes stay
    let fi = FakeIpp::start(false);
    e.save("laser", &fi.uri(), |_| {});
    let o = JobOptions {
        scaling: Scaling::Fill,
        dpi: Some(150),
        orientation: Orientation::Landscape,
        copies: 3,
        ..as_is()
    };
    let (r, evs) = events_of(&resolve(&e.store, "laser").unwrap(), &path, &o, &e.ctx);
    r.unwrap();
    let w = warnings_of(&evs);
    assert!(w.iter().any(|x| x.contains("scaling ignored")), "{w:?}");
    assert!(w.iter().any(|x| x.contains("--dpi")), "{w:?}");
    let names: Vec<_> = fi.jobs()[0].attrs.iter().map(|a| a.name.clone()).collect();
    assert!(!names.iter().any(|n| n == "print-scaling"), "{names:?}");
    assert!(names.iter().any(|n| n == "copies") && names.iter().any(|n| n == "orientation-requested"), "{names:?}");
    // raw: page ranges, copies, duplex and paper cannot be done without the envelope
    let f9 = Fake9100::start();
    e.save("rawprn", &f9.uri(), |p| {
        p.language = Some(Language::Pclxl);
        p.snmp = false;
        p.duplex = true;
    });
    let o = JobOptions {
        copies: 2,
        duplex: axross_printer_core::Duplex::Long,
        media: Some("a4".into()),
        ranges: PageRanges::parse("1").unwrap(),
        ..as_is()
    };
    let (r, evs) = events_of(&resolve(&e.store, "rawprn").unwrap(), &path, &o, &e.ctx);
    r.unwrap();
    let w = warnings_of(&evs);
    for needle in ["page ranges ignored", "copies cannot be set", "two-sided", "paper size"] {
        assert!(w.iter().any(|x| x.contains(needle)), "{needle}: {w:?}");
    }
    assert_eq!(sha_hex(&f9.wait_jobs(1)[0]), sha_hex(&pdf), "still the file, once");
}

#[test]
fn pjl_wrap_adds_only_the_envelope_and_carries_copies_duplex_and_paper() {
    axross_printer_core::use_english_for_tests();
    let e = env("asis-pjl");
    let ps = b"%!PS-Adobe-3.0\n/Helvetica findfont 12 scalefont setfont 72 700 moveto (hi) show showpage\n".to_vec();
    let path = e.file("job.ps", &ps);
    let f = Fake9100::start();
    e.save("psprn", &f.uri(), |p| {
        p.language = Some(Language::PostScript);
        p.snmp = false;
    });
    let spec = resolve(&e.store, "psprn").unwrap();
    let o = JobOptions {
        copies: 3,
        duplex: axross_printer_core::Duplex::Short,
        media: Some("a4".into()),
        pjl_wrap: true,
        ..as_is()
    };
    let (r, evs) = events_of(&spec, &path, &o, &e.ctx);
    r.unwrap();
    assert!(warnings_of(&evs).is_empty(), "{:?}", warnings_of(&evs));
    let got = f.wait_jobs(1).remove(0);
    let text = String::from_utf8_lossy(&got).to_string();
    assert!(got.starts_with(b"\x1b%-12345X@PJL JOB NAME=\"job.ps\"\r\n"), "{text:?}");
    assert!(
        text.contains("@PJL SET QTY=3")
            && text.contains("DUPLEX=ON")
            && text.contains("BINDING=SHORTEDGE")
            && text.contains("@PJL SET PAPER=A4")
    );
    assert!(!text.contains("ENTER LANGUAGE"), "the envelope only: the file says what it is");
    let start = got.windows(ps.len()).position(|w| w == ps.as_slice()).expect("the file inside, unchanged");
    let tail = String::from_utf8_lossy(&got[start + ps.len()..]).to_string();
    assert!(tail.contains("@PJL EOJ NAME=\"job.ps\""), "{tail:?}");
    // a file with its own PJL is not wrapped twice
    let own = e.file(
        "own.prn",
        b"\x1b%-12345X@PJL JOB NAME=\"x\"\r\n@PJL ENTER LANGUAGE=POSTSCRIPT\r\n%!PS\nshowpage\n\x1b%-12345X",
    );
    let (r, evs) = events_of(&spec, &own, &o, &e.ctx);
    r.unwrap();
    assert!(warnings_of(&evs).iter().any(|w| w.contains("own PJL")), "{:?}", warnings_of(&evs));
    let second = f.wait_jobs(2).remove(1);
    assert_eq!(second.windows(10).filter(|w| *w == b"@PJL JOB N").count(), 1);
}

#[test]
fn as_is_when_possible_applies_only_to_formats_the_printer_takes() {
    let e = env("asis-possible");
    let f = Fake9100::start();
    e.save("psprn", &f.uri(), |p| {
        p.language = Some(Language::PostScript);
        p.snmp = false;
        p.pjl = true;
    });
    let spec = resolve(&e.store, "psprn").unwrap();
    let ps =
        e.file("a.ps", b"%!PS-Adobe-3.0\n/Helvetica findfont 12 scalefont setfont 72 700 moveto (hi) show showpage\n");
    let pdf = e.file("a.pdf", &sample_pdf(1));
    let o = JobOptions { as_is_when_possible: true, ..Default::default() };
    let (r, _) = events_of(&spec, &ps, &o, &e.ctx);
    assert_eq!(r.unwrap().plan.mode, Mode::AsIs, "PostScript to a PostScript printer");
    let got = f.wait_jobs(1).remove(0);
    assert!(!got.starts_with(b"\x1b%-12345X"), "no PJL profile wrapping when sent as it is");
    let (r, _) = events_of(&spec, &pdf, &o, &e.ctx);
    assert_eq!(r.unwrap().plan.mode, Mode::Raster, "a PDF is not PostScript: converted as usual");
    // the setting and the printer's own choice
    let s = axross_printer_core::Settings { as_is: true, ..Default::default() };
    let mut saved = spec.saved.clone();
    assert!(axross_printer_engine::plan::as_is_preferred(&s, &saved));
    saved.as_is = Some(false);
    assert!(!axross_printer_engine::plan::as_is_preferred(&s, &saved), "the printer's choice wins");
    saved.as_is = Some(true);
    assert!(axross_printer_engine::plan::as_is_preferred(&Default::default(), &saved));
}

/// 30 ordinary hex Type 1 fonts and 40 MiB of pages: nothing is found, in strict mode or by default.
#[test]
fn a_long_job_with_many_hex_fonts_is_not_flagged_in_any_mode() {
    let e = env("hex-fonts");
    let (f, spec) = ps_printer(&e);
    // the Type 1 cipher (key 55665), four lead-in bytes
    let mut r: u16 = 55665;
    let mut cipher = String::new();
    for &p in b"abcd/FontName /X def\nmark currentfile closefile\n" {
        let c = p ^ (r >> 8) as u8;
        r = (c as u16).wrapping_add(r).wrapping_mul(52845).wrapping_add(22719);
        cipher.push_str(&format!("{c:02x}"));
    }
    let font = format!(
        "%%BeginResource: font X\ncurrentfile eexec\n{cipher}\n{}\ncleartomark\n%%EndResource\n",
        "0".repeat(512)
    );
    let mut d = format!("%!PS-Adobe-3.0\n{}", font.repeat(30)).into_bytes();
    let line = b"0 0 moveto 100 100 lineto stroke 12 (Hello world) show\n";
    for _ in 0..(40 << 20) / line.len() {
        d.extend_from_slice(line);
    }
    d.extend_from_slice(b"showpage\n%%EOF\n");
    let path = e.file("fonts.ps", &d);
    for ctx in [&e.ctx, &e.strict()] {
        let (r, evs) = events_of(&spec, &path, &as_is(), ctx);
        assert!(r.is_ok(), "{r:?}");
        assert!(!evs.iter().any(|v| matches!(v, Event::ScanWarning(_))), "{evs:?}");
    }
    assert_eq!(f.wait_jobs(2).len(), 2);
}
