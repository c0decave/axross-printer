//! The README's pictures (docs/screenshots/): the window drawn by the
//! software rasterizer of shot.rs against fake printers on loopback.
//! `AXP_SCREENSHOTS=DIR cargo test -p axross-printer-gui screenshots -- --ignored`
//! writes them; `AXP_SCREENSHOTS_CHECK=DIR` compares with DIR (CI).

use crate::app::App;
use crate::shot::Canvas;
use crate::testrig::Rig;
use axross_printer_core::Language;
use axross_printer_discover::Discovered;
use axross_printer_ipp::codec::{Attribute, Value};
use axross_printer_testkit::fake9100::Fake9100;
use axross_printer_testkit::fakeipp::FakeIpp;
use axross_printer_testkit::report_pdf;
use egui::Rect;
use std::time::Duration;

fn set(f: &FakeIpp, name: &str, vals: Vec<Value>) {
    let mut s = f.state.lock().unwrap();
    s.attrs.retain(|a| a.name != name);
    s.attrs.push(Attribute::set(name, vals));
}

fn name(n: &str) -> Value {
    Value::Name(n.into())
}

fn inkjet(f: &FakeIpp) {
    set(f, "printer-make-and-model", vec![Value::Text("Axross Photo Inkjet P600".into())]);
    set(f, "printer-state", vec![Value::Enum(4)]);
    set(
        f,
        "marker-names",
        ["Black", "Cyan", "Magenta", "Yellow", "Light cyan", "Light magenta"].iter().map(|n| name(n)).collect(),
    );
    set(f, "marker-levels", [64, 71, 42, 90, 18, 55].iter().map(|v| Value::Integer(*v)).collect());
    set(
        f,
        "marker-colors",
        ["#0A0A0A", "#00B7EB", "#E4007C", "#FFDD00", "#7FD6F5", "#F28AC0"].iter().map(|n| name(n)).collect(),
    );
    set(f, "marker-types", (0..6).map(|_| Value::Keyword("ink-cartridge".into())).collect());
    set(f, "marker-low-levels", (0..6).map(|_| Value::Integer(20)).collect());
    set(f, "media-ready", vec![Value::Keyword("na_letter_8.5x11in".into()), Value::Keyword("iso_a4_210x297mm".into())]);
}

#[test]
#[ignore = "writes PNGs: AXP_SCREENSHOTS=DIR cargo test -p axross-printer-gui screenshots -- --ignored"]
fn screenshots() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let path = |v: std::ffi::OsString| {
        let p = std::path::PathBuf::from(v);
        if p.is_absolute() { p } else { root.join(p) }
    };
    let write = std::env::var_os("AXP_SCREENSHOTS").map(path);
    let check = std::env::var_os("AXP_SCREENSHOTS_CHECK").map(path);
    if write.is_none() && check.is_none() {
        return;
    }
    if let Some(dir) = &write {
        std::fs::create_dir_all(dir).unwrap();
    }
    let rig = Rig::new("shots");
    let laser = FakeIpp::start(false);
    set(&laser, "printer-make-and-model", vec![Value::Text("Axross Colour Laser C400".into())]);
    let photo = FakeIpp::start(true);
    inkjet(&photo);
    let raw = Fake9100::start();
    rig.save("Office laser", &laser.uri(), |_| {});
    rig.save("Photo inkjet", &photo.uri(), |_| {});
    rig.save_raw("Warehouse labels", &raw.uri(), Language::Pclxl);
    rig.save_raw("Dock printer", "socket://127.0.0.1:1", Language::Pcl);
    // the photo printer's certificate is trusted already
    let hp = format!("127.0.0.1:{}", photo.port);
    rig.store().set_pin(&hp, &axross_printer_testkit::fakeipp::sha_hex(axross_printer_testkit::CERT1)).unwrap();
    let pdf = rig.file("Quarterly report.pdf", &report_pdf());
    // a job the laser holds
    {
        let mut s = laser.state.lock().unwrap();
        s.jobs.push(axross_printer_testkit::fakeipp::Job {
            id: 1,
            name: "Delivery notes.pdf".into(),
            format: "application/pdf".into(),
            state: 5,
            attrs: vec![],
            data: vec![0; 40_000],
        });
        s.jobs.push(axross_printer_testkit::fakeipp::Job {
            id: 2,
            name: "Quarterly report.pdf".into(),
            format: "application/pdf".into(),
            state: 3,
            attrs: vec![],
            data: vec![0; 90_000],
        });
        s.jobs.push(axross_printer_testkit::fakeipp::Job {
            id: 3,
            name: "Invoice 2217.pdf".into(),
            format: "application/pdf".into(),
            state: 9,
            attrs: vec![],
            data: vec![0; 20_000],
        });
    }
    let ctx = egui::Context::default();
    let ppp = 1.25;
    ctx.set_pixels_per_point(ppp);
    let mut app: App = rig.app(&ctx);
    app.poll_every = Duration::from_secs(3600);
    let (sw, sh) = (1280.0f32, 900.0f32);
    let screen = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(sw, sh));
    let mut canvas = Canvas::new((sw * ppp) as usize, (sh * ppp) as usize);
    let frame = |app: &mut App, canvas: &mut Canvas, keep: bool| {
        let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
        let out = ctx.run_ui(input, |ui| app.draw(ui));
        let egui::FullOutput { mut textures_delta, shapes, .. } = out;
        canvas.apply_textures(&textures_delta);
        textures_delta.clear();
        if keep {
            let prims = ctx.tessellate(shapes, ppp);
            canvas.px.iter_mut().for_each(|p| *p = [0.0, 0.0, 0.0, 1.0]);
            canvas.draw(&prims, ppp);
        }
    };
    let settle = |app: &mut App, canvas: &mut Canvas, secs: u64, cond: &dyn Fn(&App) -> bool| {
        let end = std::time::Instant::now() + Duration::from_secs(secs);
        while std::time::Instant::now() < end {
            frame(app, canvas, false);
            if cond(app) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        for _ in 0..25 {
            frame(app, canvas, false);
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    settle(&mut app, &mut canvas, 15, &|a| {
        a.printers.iter().all(|p| !p.loading)
            && a.printers.len() == 4
            && a.row("Office laser").is_some_and(|r| r.info.is_some() && !r.jobs.is_empty())
    });
    // the photo printer and the labels printer need their info too
    for n in ["Photo inkjet", "Warehouse labels", "Dock printer"] {
        app.selected = Some(n.into());
        let n = n.to_string();
        if app.row(&n).is_some_and(|r| r.info.is_none()) {
            app.row_mut(&n).unwrap().loading = false;
            app.refresh(&n);
        }
    }
    settle(&mut app, &mut canvas, 15, &|a| {
        a.printers.iter().all(|p| !p.loading && (p.info.is_some() || p.error.is_some()))
    });
    app.selected = Some("Office laser".into());
    app.history = vec![axross_printer_engine::history::Entry {
        time: 1,
        printer: "Office laser".into(),
        name: "Invoice 2217.pdf".into(),
        pages: 1,
        bytes: 20000,
        job_id: Some(3),
        result: "sent".into(),
    }];
    app.discovered = vec![Discovered {
        name: "Front desk MFP".into(),
        make_model: "Axross MFP M300".into(),
        uuid: String::new(),
        uris: vec![axross_printer_core::PrinterUri::parse("ipps://192.168.1.71/ipp/print").unwrap()],
        formats: vec![],
        languages: vec![],
        color: Some(true),
        duplex: Some(true),
        admin_url: String::new(),
        host: "192.168.1.71".into(),
        off_network: false,
    }];
    let mut stale = Vec::new();
    for dark in [true, false] {
        app.dark = dark;
        crate::theme::apply(&ctx, dark);
        let mode = if dark { "dark" } else { "light" };
        type Setup = Box<dyn Fn(&mut App)>;
        let mut shots: Vec<(String, Setup)> = Vec::new();
        shots.push((format!("main-{mode}"), Box::new(|a: &mut App| a.selected = Some("Office laser".into()))));
        shots.push((format!("inkjet-{mode}"), Box::new(|a: &mut App| a.selected = Some("Photo inkjet".into()))));
        let pdf2 = pdf.clone();
        shots.push((
            format!("print-{mode}"),
            Box::new(move |a: &mut App| {
                a.selected = Some("Office laser".into());
                a.open_print(Some(pdf2.clone()));
                if let Some(p) = a.print.as_mut() {
                    p.opts.duplex = axross_printer_core::Duplex::Long;
                    p.copies_text = "2".into();
                }
            }),
        ));
        shots.push((
            format!("add-{mode}"),
            Box::new(|a: &mut App| {
                a.print = None;
                a.open_add(Some("ipp://192.168.1.88/ipp/print".into()));
                a.probe("ipp://192.168.1.88/ipp/print".into());
            }),
        ));
        for (name, setup) in shots {
            if name.starts_with("print") {
                setup(&mut app);
                app.refresh_print_dialog();
                settle(&mut app, &mut canvas, 20, &|a| {
                    a.print.as_ref().is_some_and(|p| p.texture.is_some() && matches!(p.plan, Some(Ok(_))))
                });
                // (the picture shows a friendlier path than the temporary folder's)
                if let Some(p) = app.print.as_mut() {
                    p.path = "~/Documents/Quarterly report.pdf".into();
                    p.dirty_at = None;
                }
                for _ in 0..3 {
                    frame(&mut app, &mut canvas, false);
                }
            } else if name.starts_with("add") {
                app.add = None;
                setup(&mut app);
                for _ in 0..25 {
                    frame(&mut app, &mut canvas, false);
                    std::thread::sleep(Duration::from_millis(20));
                }
            } else {
                app.print = None;
                app.add = None;
                setup(&mut app);
                for _ in 0..6 {
                    frame(&mut app, &mut canvas, false);
                }
            }
            frame(&mut app, &mut canvas, true);
            if let Some(dir) = &write {
                canvas.png(&dir.join(format!("{name}.png"))).unwrap();
            }
            if let Some(dir) = &check {
                let off = canvas.differs_from(&dir.join(format!("{name}.png"))).unwrap();
                if off > 0.002 {
                    stale.push(format!("{name}.png ({:.2} % of the pixels)", off * 100.0));
                }
            }
        }
        app.print = None;
        app.add = None;
        // the certificate question
        app.selected = Some("Office laser".into());
        app.trust = Some(crate::app::TrustDialog {
            cert: axross_printer_core::error::CertInfo {
                host: "192.168.1.71:631".into(),
                sha256: axross_printer_testkit::fakeipp::sha_hex(axross_printer_testkit::CERT2),
                subject: "Axross MFP M300 (axross)".into(),
                issuer: "Axross MFP M300 (axross)".into(),
                not_before: "2025-03-04 09:12 UTC".into(),
                not_after: "2035-03-02 09:12 UTC".into(),
                self_signed: true,
            },
            old: None,
            confirmed: false,
            retry: crate::app::Retry::Info("Office laser".into()),
        });
        for _ in 0..25 {
            frame(&mut app, &mut canvas, false);
            std::thread::sleep(Duration::from_millis(20));
        }
        frame(&mut app, &mut canvas, true);
        let name = format!("trust-{mode}");
        if let Some(dir) = &write {
            canvas.png(&dir.join(format!("{name}.png"))).unwrap();
        }
        if let Some(dir) = &check {
            let off = canvas.differs_from(&dir.join(format!("{name}.png"))).unwrap();
            if off > 0.002 {
                stale.push(format!("{name}.png ({:.2} % of the pixels)", off * 100.0));
            }
        }
        app.trust = None;
    }
    assert!(
        stale.is_empty(),
        "screenshots not current, render them again (AXP_SCREENSHOTS=docs/screenshots): {stale:?}"
    );
}
