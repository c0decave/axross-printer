//! axross-printer, the GUI: printers with status and supplies, a print
//! dialog with a page preview, the job queue, and the certificate and
//! plain-IPP questions. The window never touches a socket, a USB handle or a
//! document: all of it runs in `worker.rs`.
//!
//! ```text
//! axross-printer-gui                 the window (from a terminal it goes to the background)
//! axross-printer-gui --foreground    stay in the terminal (-F), also --debug
//! ```
#![deny(unsafe_code)]

#[macro_use]
extern crate axross_printer_core;

mod app;
mod browser;
mod desktop;
/// From a terminal, the window goes to the background (`--foreground` keeps it
/// there). Its unsafe: setsid and the ready pipe, reviewed there.
#[allow(unsafe_code)]
mod detach;
mod dialogs;
mod files;
#[cfg(test)]
mod files_tests;
mod files_ui;
mod fsops;
#[cfg(test)]
mod i18n_tests;
mod queue;
#[cfg(test)]
mod shot;
#[cfg(test)]
mod shots;
#[cfg(test)]
mod testrig;
mod theme;
#[cfg(test)]
mod ui_tests;
#[cfg(test)]
mod upgrade_tests;
mod views;
mod worker;

use eframe::egui;

pub use app::App;

/// `--lang xx` of this run (it wins over the setting).
pub(crate) static CLI_LANG: std::sync::OnceLock<Option<axross_printer_core::i18n::Lang>> = std::sync::OnceLock::new();

/// Switch the language of the window now (the Settings list): the command line's `--lang` still wins.
pub(crate) fn apply_language(setting: Option<&str>) {
    let cli = CLI_LANG.get().copied().flatten();
    let over = cli.map(|l| l.code().to_string()).or_else(|| setting.map(str::to_string));
    let (lang, _) = axross_printer_core::i18n::detect(over.as_deref());
    axross_printer_core::i18n::set_lang(lang);
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let _frame_mark = axross_printer_diag::heartbeat();
        self.draw(ui);
    }
}

impl App {
    /// One frame of the whole window.
    pub fn draw(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        self.printer_rects.clear();
        egui::Panel::top("top").show(ui, |ui| self.top_bar(ui));
        if self.show_history {
            egui::Panel::bottom("history").resizable(false).show(ui, |ui| self.history_panel(ui));
        }
        if !self.queue.is_empty() {
            // (a height that fits the rows, up to a scroll area of 190 points)
            let rows: f32 = self
                .queue
                .iter()
                .map(|i| {
                    30.0 + if i.warnings.is_empty() {
                        0.0
                    } else if i.details {
                        70.0
                    } else {
                        38.0
                    }
                })
                .sum();
            let h = (rows.min(190.0) + 44.0).max(80.0);
            egui::Panel::bottom("queue").resizable(false).exact_size(h).show(ui, |ui| self.queue_panel(ui));
        }
        egui::Panel::left("printers")
            .default_size(310.0)
            .size_range(260.0..=420.0)
            .show(ui, |ui| self.printer_list(ui));
        egui::CentralPanel::default().show(ui, |ui| {
            self.tab_bar(ui);
            match self.tab {
                files::Tab::Printer => self.detail(ui),
                files::Tab::Files => self.files_view(ui),
            }
        });
        self.dialogs(&ctx);
    }
}

/// The `--help` text, in the language in use.
fn help() -> String {
    format!("{}\n", t!("gui.help"))
}

fn main() -> eframe::Result<()> {
    let marker = detach::take_marker();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut debug = false;
    // the language: --lang, then the setting (read below), then AXROSS_LANG and the system
    let cli_lang = match axross_printer_core::i18n::lang_from_args(&args) {
        Ok(l) => l,
        Err(msg) => {
            eprintln!("axross-printer-gui: {msg}");
            std::process::exit(2);
        }
    };
    let _ = CLI_LANG.set(cli_lang);
    axross_printer_core::init_language(cli_lang, None);
    let mut skip_value = false;
    for a in &args {
        if std::mem::take(&mut skip_value) {
            continue;
        }
        match a.as_str() {
            "--lang" => skip_value = true,
            o if o.starts_with("--lang=") => {}
            "--foreground" | "-F" => {}
            "--debug" => debug = true,
            "--version" => {
                println!("axross-printer-gui {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--help" | "-h" => {
                print!("{}", help());
                return Ok(());
            }
            "--install-desktop-entry" | "--remove-desktop-entry" => {}
            o => {
                eprintln!("axross-printer-gui: {}", t!("gui.err.unknown_option", opt = o));
                std::process::exit(2);
            }
        }
    }
    if let Some(first) = args.first()
        && let Some(code) = crate::desktop::DESKTOP.cli(first)
    {
        std::process::exit(code);
    }
    if detach::decide(&args, &detach::facts(&marker)) {
        let passed: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
        match detach::spawn(&passed) {
            detach::Start::Exit(code) => std::process::exit(code),
            detach::Start::Run => {}
        }
    }
    #[cfg(debug_assertions)]
    fake_window(&marker);
    let mut cfg = axross_printer_diag::Config::new("axross-printer", env!("CARGO_PKG_VERSION"));
    cfg.debug = debug;
    // one variable that moves the log folder on every OS (the tests set it)
    cfg.dir = std::env::var_os("AXROSS_PRINTER_STATE_DIR").filter(|v| !v.is_empty()).map(std::path::PathBuf::from);
    cfg.targets = vec![
        "axross_printer_gui",
        "axross_printer_engine",
        "axross_printer_ipp",
        "axross_printer_raw",
        "axross_printer_usb",
        "axross_printer_discover",
    ];
    axross_printer_diag::init(cfg);
    let store_dir = match std::env::var_os("AXROSS_PRINTER_CONFIG_DIR").filter(|v| !v.is_empty()) {
        Some(d) => std::path::PathBuf::from(d),
        None => match axross_printer_core::store::config_dir() {
            Ok(d) => d,
            Err(e) => {
                eprintln!("axross-printer-gui: {e}");
                // end the run in the log first (an exit() without it is reported as a crash)
                axross_printer_diag::mark_exit(1);
                std::process::exit(1);
            }
        },
    };
    // the language of the setting (the command line's --lang still wins)
    crate::apply_language(
        axross_printer_core::Store::at(&store_dir).load_settings().ok().and_then(|s| s.language).as_deref(),
    );
    let icon = eframe::icon_data::from_png_bytes(crate::desktop::DESKTOP.window_icon_png()).ok();
    let mut vp = egui::ViewportBuilder::default()
        .with_title("axross-printer")
        .with_app_id(crate::desktop::DESKTOP.id)
        .with_inner_size([1280.0, 820.0])
        .with_min_inner_size([980.0, 640.0]);
    if let Some(i) = icon {
        vp = vp.with_icon(std::sync::Arc::new(i));
    }
    let options = eframe::NativeOptions { viewport: vp, ..Default::default() };
    let result = eframe::run_native(
        "axross-printer",
        options,
        Box::new(move |cc| {
            let ctx = cc.egui_ctx.clone();
            axross_printer_diag::set_waker({
                let ctx = ctx.clone();
                move || ctx.request_repaint()
            });
            let w = worker::start(ctx.clone(), store_dir.clone());
            let a = App::new(&ctx, w, store_dir.clone());
            // (the window is up: a parent waiting in the terminal may go)
            detach::signal_ready(&marker);
            Ok(Box::new(a))
        }),
    );
    // (the run ends in the log here: the exit handler of the diagnostics must find it done, see axross-printer's main)
    axross_printer_diag::mark_exit(i32::from(result.is_err()));
    result
}

/// The tests' stand-in for the window (tests/detach.rs; debug builds only):
/// `AXROSS_PRINTER_FAKE_WINDOW=N` says it is up, writes its pid to
/// `AXROSS_PRINTER_FAKE_PIDFILE` and ends after N seconds - no display needed.
#[cfg(debug_assertions)]
fn fake_window(marker: &detach::Marker) {
    let Some(secs) = std::env::var("AXROSS_PRINTER_FAKE_WINDOW").ok().and_then(|v| v.parse::<u64>().ok()) else {
        return;
    };
    if let Some(path) = std::env::var_os("AXROSS_PRINTER_FAKE_PIDFILE") {
        let _ = std::fs::write(path, std::process::id().to_string());
    }
    detach::signal_ready(marker);
    std::thread::sleep(std::time::Duration::from_secs(secs));
    std::process::exit(0);
}
