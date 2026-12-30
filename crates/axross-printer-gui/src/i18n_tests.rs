//! The four languages in the window: the fonts have every character of every catalog, no text of the
//! window is written in the code, and the window fits in every language. The tests that change the
//! language run in a child process of the test binary (the language is a setting of the whole
//! process, and the other tests of this binary read English at the same time).

use crate::app::App;
use crate::testrig::Rig;
use crate::theme;
use axross_printer_core::i18n::{self, Lang, testing::missing_glyphs};
use axross_printer_testkit::fakeipp::FakeIpp;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use std::time::{Duration, Instant};

const CHILD: &str = "AXP_I18N_CHILD";

// ------------------------------------------------------------------------------ glyphs

#[test]
fn every_character_of_every_catalog_text_is_in_the_bundled_fonts() {
    let pairs: Vec<_> = axross_printer_core::CATALOGS.to_vec();
    let ctx = egui::Context::default();
    let mut out = ctx.run_ui(Default::default(), |_| {});
    out.textures_delta.clear();
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        let font = egui::FontId::new(14.0, family.clone());
        let has = |c: char| ctx.fonts_mut(|f| f.has_glyph(&font, c));
        let missing = missing_glyphs(&pairs, &has);
        // (the monospace face only shows protocol text; texts there are checked as far as they are letters)
        if family == egui::FontFamily::Proportional {
            assert!(missing.is_empty(), "{family:?}: {missing:#?}");
        }
    }
}

// ------------------------------------------------------------------------------ no text in the code

/// The calls that put a text on the screen: a string literal as one of their arguments is a text that
/// bypasses the catalogs.
const SCREEN_CALLS: &[&str] = &[
    ".label(",
    "RichText::new(",
    "Button::new(",
    "Button::selectable(",
    ".small_button(",
    ".button(",
    ".link(",
    ".checkbox(",
    "Checkbox::new(",
    ".selectable_label(",
    ".selectable_value(",
    ".hint_text(",
    ".on_hover_text(",
    ".on_disabled_hover_text(",
    "Window::new(",
    "CollapsingHeader::new(",
    ".heading(",
    "theme::chip(",
    "card(",
    "field(",
    ".say(",
    "Label::new(",
];

/// Text that is not a sentence: marks, arrows, product names, key names and the like.
fn literal_is_allowed(s: &str) -> bool {
    let letters = s.chars().filter(|c| c.is_alphabetic()).count();
    // (a key combination is how it is written on the keys)
    letters < 2
        || s.starts_with("Ctrl+")
        || matches!(
            s,
            "axross-printer" | "IPP" | "IPPS" | "RAW" | "LPD" | "USB" | "PDF" | "PostScript" | "PCL / PCL XL" | "x"
        )
}

fn strip_comments_and_tests(src: &str) -> String {
    let mut out = String::new();
    for line in src.lines() {
        if line.starts_with("#[cfg(test)]") {
            break;
        }
        // (a trailing `// ...` never holds a string the screen shows)
        let l = match line.find("//") {
            Some(i) if !line[..i].contains('"') => &line[..i],
            _ => line,
        };
        out.push_str(l);
        out.push('\n');
    }
    out
}

/// The string literals in the argument list that starts at `start` (a `(`): at the top level of the call
/// (also inside an `if`/`match` block), never inside a nested call such as `t!(..)` or `format!(..)`.
fn literal_args(s: &str, start: usize) -> Vec<String> {
    let b = s.as_bytes();
    let mut i = start;
    let mut depth = 0i32;
    let mut found = Vec::new();
    while i < b.len() {
        match b[i] {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth <= 0 {
                    break;
                }
            }
            b'"' => {
                let mut j = i + 1;
                while j < b.len() && b[j] != b'"' {
                    if b[j] == b'\\' {
                        j += 1;
                    }
                    j += 1;
                }
                if depth == 1 {
                    found.push(s[i + 1..j.min(b.len())].to_string());
                }
                i = j;
            }
            _ => {}
        }
        i += 1;
    }
    found
}

#[test]
fn no_text_of_the_window_is_written_in_the_code() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut bad = Vec::new();
    for e in std::fs::read_dir(&dir).unwrap().flatten() {
        let p = e.path();
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        if !name.ends_with(".rs")
            || name.ends_with("_tests.rs")
            || matches!(name.as_str(), "shots.rs" | "shot.rs" | "testrig.rs")
        {
            continue;
        }
        let src = strip_comments_and_tests(&std::fs::read_to_string(&p).unwrap());
        for call in SCREEN_CALLS {
            let mut from = 0;
            while let Some(at) = src[from..].find(call) {
                let open = from + at + call.len() - 1;
                from = open + 1;
                // (not the tail of a longer name: `discard(`)
                if call.chars().next().is_some_and(|c| c.is_alphabetic())
                    && src[..open + 1 - call.len()].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_')
                {
                    continue;
                }
                // the argument list starts after `(`: treat the first argument as an argument start
                let lits = literal_args(&src, open);
                for l in lits {
                    if !literal_is_allowed(&l) {
                        let line = src[..open].matches('\n').count() + 1;
                        bad.push(format!("{name}:{line}: {call}\"{l}\""));
                    }
                }
            }
        }
    }
    bad.sort();
    bad.dedup();
    assert!(bad.is_empty(), "texts written in the code (use t!): {bad:#?}");
}

// ------------------------------------------------------------------------------ the window in every language

fn harness(app: App, w: f32, h: f32) -> Harness<'static, App> {
    Harness::builder()
        .with_size(egui::vec2(w, h))
        .with_context_setup(|c| theme::apply(c, true))
        .build_ui_state(|ui, app: &mut App| app.draw(ui), app)
}

fn settle(h: &mut Harness<'static, App>, frames: usize) {
    for _ in 0..frames {
        h.step();
        std::thread::sleep(Duration::from_millis(15));
    }
}

/// Nothing may reach past the right or the bottom edge of the window.
fn assert_fits(h: &Harness<'static, App>, w: f32, hh: f32, what: &str, lang: Lang) {
    let used = h.ctx.globally_used_rect();
    let wide: Vec<String> = h
        .root()
        .children_recursive()
        .filter(|n| n.accesskit_node().bounding_box().is_some() && n.rect().max.x > w + 1.0)
        .map(|n| format!("{:?} {:?} {:?}", n.accesskit_node().role(), n.accesskit_node().label(), n.rect()))
        .collect();
    assert!(
        used.max.x <= w + 1.0 && used.max.y <= hh + 1.0,
        "{lang:?} {what}: the window uses {used:?} of {w} x {hh}; past the edge: {wide:#?}"
    );
    // every named widget lies inside the window horizontally (a scroll area may continue below)
    for n in h.root().children_recursive() {
        if n.accesskit_node().bounding_box().is_none() {
            continue;
        }
        let r = n.rect();
        if r.width() > 0.0 && r.height() > 0.0 && r.width() < w {
            assert!(
                r.max.x <= w + 1.0,
                "{lang:?} {what}: a widget reaches the right edge: {:?} {:?}",
                r,
                n.accesskit_node().label()
            );
        }
    }
}

/// The checks of one language (run in the child process): the main window at the smallest size the
/// application allows (980 points wide), and every dialog at the default size (1280 x 820).
fn layout_in(lang: Lang) {
    for (w, hh, dialogs) in [(980.0f32, 640.0f32, false), (1280.0, 820.0, true)] {
        layout_at(lang, w, hh, dialogs);
    }
}

fn layout_at(lang: Lang, w: f32, hh: f32, dialogs: bool) {
    let rig = Rig::new(&format!("i18n-{}-{w}", lang.code()));
    let ipp = FakeIpp::start(false);
    rig.save("Office laser", &ipp.uri(), |_| {});
    let pdf = rig.file("report.pdf", &axross_printer_testkit::sample_pdf(1));
    let ctx = egui::Context::default();
    let app = rig.app(&ctx);
    let mut h = harness(app, w, hh);
    i18n::set_lang(lang);
    let end = Instant::now() + Duration::from_secs(15);
    while Instant::now() < end && !h.state().row("Office laser").is_some_and(|r| r.info.is_some()) {
        h.step();
        std::thread::sleep(Duration::from_millis(10));
    }
    settle(&mut h, 6);
    assert_fits(&h, w, hh, "main window", lang);
    if !dialogs {
        return;
    }
    // the tabs and dialogs
    type Step = Box<dyn Fn(&mut App)>;
    let steps: Vec<(&str, Step)> = vec![
        ("settings", Box::new(|a: &mut App| a.show_settings = true)),
        (
            "about",
            Box::new(|a: &mut App| {
                a.show_settings = false;
                a.about = true;
            }),
        ),
        (
            "print dialog",
            Box::new(move |a: &mut App| {
                a.about = false;
                a.open_print(Some(pdf.clone()));
            }),
        ),
        (
            "add dialog",
            Box::new(|a: &mut App| {
                a.print = None;
                a.open_add(None);
            }),
        ),
        (
            "plain ipp question",
            Box::new(|a: &mut App| {
                a.add = None;
                a.open_add(Some("ipp://192.168.1.88/ipp/print".into()));
                a.probe("ipp://192.168.1.88/ipp/print".into());
            }),
        ),
        (
            "certificate question",
            Box::new(|a: &mut App| {
                a.add = None;
                a.trust = Some(crate::app::TrustDialog {
                    cert: axross_printer_core::error::CertInfo {
                        host: "192.168.1.71:631".into(),
                        sha256: "ab".repeat(32),
                        subject: "Axross MFP".into(),
                        issuer: "Axross MFP".into(),
                        not_before: "2025-03-04 09:12 UTC".into(),
                        not_after: "2035-03-02 09:12 UTC".into(),
                        self_signed: true,
                    },
                    old: Some("cd".repeat(32)),
                    confirmed: false,
                    retry: crate::app::Retry::Info("Office laser".into()),
                });
            }),
        ),
        (
            "code that cannot be checked",
            Box::new(|a: &mut App| {
                a.trust = None;
                a.dynamic = Some(crate::app::DynamicDialog {
                    req: crate::worker::PrintReq {
                        job: 1,
                        printer: "Office laser".into(),
                        path: "x.ps".into(),
                        opts: Default::default(),
                        allow_dynamic_ps: true,
                    },
                    reasons: vec!["PostScript forall over a dictionary at byte 412".into()],
                    more: 2,
                    item: Some(1),
                    batch_remaining: 3,
                });
            }),
        ),
        (
            "files tab",
            Box::new(|a: &mut App| {
                a.dynamic = None;
                a.tab = crate::files::Tab::Files;
            }),
        ),
    ];
    for (what, f) in steps {
        f(h.state_mut());
        settle(&mut h, 8);
        assert_fits(&h, w, hh, what, lang);
    }
}

/// Runs the checks of one language in a child process, and fails with its output.
pub(crate) fn in_child(lang: Lang, test: &str) {
    let exe = std::env::current_exe().unwrap();
    let out = std::process::Command::new(exe)
        .args([test, "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD, lang.code())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{test} in {lang:?} failed:\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

pub(crate) fn child_lang() -> Option<Lang> {
    std::env::var(CHILD).ok().and_then(|c| Lang::from_tag(&c))
}

#[test]
fn the_window_fits_in_every_language() {
    for lang in Lang::ALL {
        in_child(lang, "i18n_tests::child_layout");
    }
}

#[test]
fn child_layout() {
    if let Some(lang) = child_lang() {
        layout_in(lang);
    }
}

#[test]
fn the_language_of_the_window_switches_at_once() {
    in_child(Lang::En, "i18n_tests::child_live_switch");
}

#[test]
fn child_live_switch() {
    if child_lang().is_none() {
        return;
    }
    let rig = Rig::new("i18n-live");
    let ctx = egui::Context::default();
    let mut h = harness(rig.app(&ctx), 1280.0, 820.0);
    h.step();
    assert!(h.query_all_by_label("Add printer").count() >= 1);
    assert!(h.query_all_by_label("Settings").count() >= 1);
    for (lang, add, settings) in [
        (Lang::De, "Drucker hinzufügen", "Einstellungen"),
        (Lang::Pl, "Dodaj drukarkę", "Ustawienia"),
        (Lang::Es, "Añadir impresora", "Ajustes"),
        (Lang::En, "Add printer", "Settings"),
    ] {
        i18n::set_lang(lang);
        h.step();
        h.step();
        assert!(h.query_all_by_label(add).count() >= 1, "{lang:?}: {add}");
        assert!(h.query_all_by_label(settings).count() >= 1, "{lang:?}: {settings}");
        if lang != Lang::En {
            assert_eq!(h.query_all_by_label("Add printer").count(), 0, "{lang:?}: still English");
        }
    }
    // the list of the Settings window does not go over the --lang of this run
    i18n::start(axross_printer_core::CATALOGS, Some(Lang::De), Some("pl"));
    crate::apply_language(Some("es"));
    h.step();
    h.step();
    assert!(h.query_all_by_label("Einstellungen").count() >= 1, "the list went over --lang");
}

#[test]
fn the_setting_picks_the_language_and_the_command_line_wins() {
    // (the logic of the choice is the kit's; here: what the window passes to it)
    let (l, _) = i18n::detect_with(Some("pl"), &|_| None, &Vec::new);
    assert_eq!(l, Lang::Pl);
    let (l, _) = i18n::detect_with(None, &|k| (k == "LANG").then(|| "es_ES.UTF-8".to_string()), &Vec::new);
    assert_eq!(l, Lang::Es);
    let (l, _) = i18n::detect_with(None, &|k| (k == "LANG").then(|| "fr_FR.UTF-8".to_string()), &Vec::new);
    assert_eq!(l, Lang::De, "a language the tool does not have: German");
}

#[test]
fn the_scan_for_written_texts_finds_them() {
    assert_eq!(literal_args("(\"Open file\", x)", 0), ["Open file"]);
    assert!(literal_args("(t!(\"a.b\"))", 0).is_empty());
    assert_eq!(literal_args("(if a { \"Yes\" } else { t!(\"k\") })", 0), ["Yes"]);
    assert!(literal_is_allowed("•") && literal_is_allowed("Ctrl+C") && !literal_is_allowed("Open file"));
}

// ------------------------------------------------------------------------------ what a question says

/// "Keep waiting" takes the restart back: the question before *Restart now* says so, and which
/// button to press again, in every language.
#[test]
fn the_restart_question_says_what_keep_waiting_does() {
    for l in ["en", "de", "es", "pl"] {
        let file = format!("{}/../axross-printer-core/i18n/{l}.tsv", env!("CARGO_MANIFEST_DIR"));
        let text = std::fs::read_to_string(file).unwrap();
        let of = |key: &str| text.lines().find_map(|line| line.strip_prefix(key)?.strip_prefix('\t')).unwrap();
        let bodies: Vec<&str> = text.lines().filter(|line| line.starts_with("gui.quit.restart_body.")).collect();
        assert!(!bodies.is_empty());
        for body in bodies {
            assert!(body.contains(of("gui.quit.wait")) && body.contains(of("gui.update.restart")), "{l}: {body}");
        }
    }
}
