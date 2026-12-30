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
// (a GUI program on Windows: no console window opened beside it; started in a terminal it attaches to
// that one for --help and what it says)
#![cfg_attr(windows, windows_subsystem = "windows")]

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
mod interrupted;
/// macOS: the window without winit's default app menu (its Quit took Cmd+Q past the question). Its unsafe:
/// AppKit messages, reviewed there.
#[allow(unsafe_code)]
mod macos_menu;
mod queue;
mod quit;
#[cfg(test)]
mod quit_tests;
#[cfg(test)]
mod shot;
#[cfg(test)]
mod shots;
/// SIGTERM and SIGINT close the window. Its unsafe: the handler, reviewed there.
#[allow(unsafe_code)]
mod signals;
#[cfg(test)]
mod testrig;
mod theme;
#[cfg(test)]
mod ui_tests;
mod updater;
#[cfg(test)]
mod updater_tests;
#[cfg(test)]
mod upgrade_tests;
mod views;
mod worker;

use eframe::egui;

pub use app::App;

/// Switch the language of the window now (the Settings list): `--lang` and `AXROSS_LANG` still win.
pub(crate) fn apply_language(setting: Option<&str>) {
    axross_printer_core::i18n::choose(setting);
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let _frame_mark = axross_printer_diag::heartbeat();
        self.draw(ui);
    }

    /// Every way out ends here: what is not finished is logged and kept for the next start.
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.drop_unfinished();
    }
}

impl App {
    /// One frame of the whole window.
    pub fn draw(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        // (Ctrl+Q, and the window's close button while jobs are not finished: the question first)
        self.quit_keys(&ctx);
        self.hold_close(&ctx);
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

/// Whether a window can be shown at all here. Without a display (a start over ssh) a watched first
/// start says nothing about the new program: it stays to be watched.
fn can_show_window(env: &dyn Fn(&str) -> Option<std::ffi::OsString>) -> bool {
    cfg!(any(windows, target_os = "macos"))
        || ["DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET"].iter().any(|k| env(k).is_some_and(|v| !v.is_empty()))
}

/// The arguments before `--`: what follows it are files, whatever they look like.
fn options(args: &[String]) -> &[String] {
    args.split(|a| a == "--").next().unwrap_or(args)
}

/// A file named on the command line, as an absolute path.
fn file_argument(a: &std::ffi::OsStr) -> std::path::PathBuf {
    std::path::absolute(a).unwrap_or_else(|_| a.into())
}

/// The `--help` text, in the language in use.
fn help() -> String {
    format!("{}\n", t!("gui.help"))
}

/// A GUI program on Windows has no console; started from one it writes to that one (--help, --version,
/// a start that fails).
#[cfg(windows)]
#[allow(unsafe_code)]
fn attach_to_the_terminal() {
    use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
    // SAFETY: no arguments but a constant; fails harmlessly without a parent console
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

fn main() -> eframe::Result<()> {
    #[cfg(windows)]
    attach_to_the_terminal();
    let marker = detach::take_marker();
    // (a file name need not be UTF-8, and `args()` panics on one: options are matched on a lossy copy, files
    // keep their bytes up to `print_paths`, which leaves out and names those that are not UTF-8)
    let given: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let args: Vec<String> = given.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    let mut debug = false;
    // the language: --lang, then AXROSS_LANG, then the setting (read below), then the system's
    let cli_lang = match axross_printer_core::i18n::lang_from_args(options(&args)) {
        Ok(l) => l,
        Err(msg) => {
            eprintln!("axross-printer-gui: {msg}");
            std::process::exit(2);
        }
    };
    axross_printer_core::init_language(cli_lang, None);
    let mut skip_value = false;
    let mut only_files = false;
    // (files to print: shown in the print dialog once the window is up, printed only on the user's click)
    let mut files: Vec<std::path::PathBuf> = vec![];
    for (a, raw) in args.iter().zip(&given) {
        if only_files {
            files.push(file_argument(raw));
            continue;
        }
        if std::mem::take(&mut skip_value) {
            continue;
        }
        match a.as_str() {
            "--" => only_files = true,
            "--lang" => skip_value = true,
            o if o.starts_with("--lang=") => {}
            "--foreground" | "-F" | "--after-update" => {}
            "--self-test" => {
                // (what the updater runs on a new program before it replaces this one: it starts here)
                println!(
                    "{}",
                    axross_printer_update::self_test_answer(
                        axross_printer_update::Product::Gui,
                        axross_printer_update::Version::current()
                    )
                );
                return Ok(());
            }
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
            o if o.starts_with('-') => {
                eprintln!("axross-printer-gui: {}", t!("gui.err.unknown_option", opt = o));
                std::process::exit(2);
            }
            _ => files.push(file_argument(raw)),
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
    // (macOS: the window's event loop looked at - no menu item takes Cmd+Q; tests/macos_menu.rs)
    #[cfg(target_os = "macos")]
    if std::env::var_os(macos_menu::CHECK_ENV).is_some() {
        match macos_menu::items_with_cmd_q() {
            Ok(n) => {
                println!("menu items with cmd-Q: {n}");
                std::process::exit(if n == 0 { 0 } else { 1 });
            }
            Err(e) => {
                println!("the menu could not be looked at: {e}");
                std::process::exit(2);
            }
        }
    }
    // (the first start of a program the updater put in place: watched - where the one before never
    // drew its window, the old one is put back and run instead)
    {
        use axross_printer_update::{FirstStart, Install, Product, Version, first_start};
        let install = Install::current(Product::Gui);
        if can_show_window(&|k| std::env::var_os(k))
            && install.can_update()
            && let FirstStart::RolledBack(old) = first_start(&install.target, Version::current())
        {
            eprintln!(
                "axross-printer-gui: {}",
                t!("gui.update.start_rolled_back", version = Version::current().to_string())
            );
            // (the terminal that started this is told the start went well: the old program
            // replaces this process and cannot say it)
            detach::signal_ready(&marker);
            let mut command = std::process::Command::new(&old);
            command.args(std::env::args_os().skip(1));
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                let e = command.exec();
                eprintln!("axross-printer-gui: {}: {e}", old.display());
                std::process::exit(1);
            }
            #[cfg(not(unix))]
            std::process::exit(command.status().ok().and_then(|s| s.code()).unwrap_or(1));
        }
    }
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
    // the language of the setting (--lang and AXROSS_LANG still win)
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
    let options = macos_menu::window_options(vp);
    let result = eframe::run_native(
        "axross-printer",
        options,
        Box::new(move |cc| {
            let ctx = cc.egui_ctx.clone();
            signals::close_on_signals(&ctx);
            axross_printer_diag::set_waker({
                let ctx = ctx.clone();
                move || ctx.request_repaint()
            });
            let w = worker::start(ctx.clone(), store_dir.clone());
            let mut a = App::new(&ctx, w, store_dir.clone());
            a.open_files = files;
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

#[cfg(test)]
mod tests {
    use super::can_show_window;

    #[test]
    fn the_first_start_is_only_watched_where_a_window_can_be_shown() {
        let none = |_: &str| None;
        assert_eq!(can_show_window(&none), cfg!(any(windows, target_os = "macos")));
        for name in ["DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET"] {
            assert!(can_show_window(&|k| (k == name).then(|| "1".into())), "{name}");
        }
        let empty = |_: &str| Some(std::ffi::OsString::new());
        assert_eq!(can_show_window(&empty), cfg!(any(windows, target_os = "macos")));
    }
}
