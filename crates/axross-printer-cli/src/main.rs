//! axross-printer: print directly to network and USB printers.
#![forbid(unsafe_code)]

#[macro_use]
extern crate axross_printer_core;

mod args;
mod cmd;
mod out;
mod update;

use axross_printer_core::{Error, i18n};

/// The `--help` text, in the language in use.
pub fn help() -> String {
    let ind = |k: String| format!("  {k}");
    [
        t!("cli.help.intro"),
        String::new(),
        t!("cli.help.usage_title"),
        ind(t!("cli.help.usage")),
        String::new(),
        t!("cli.help.upgrade"),
        String::new(),
        t!("cli.help.update"),
        String::new(),
        t!("cli.help.printer_is"),
        String::new(),
        t!("cli.help.print_title"),
        ind(t!("cli.help.print_basic")),
        ind(t!("cli.help.print_asis")),
        ind(t!("cli.help.print_more")),
        String::new(),
        t!("cli.help.conn_title"),
        ind(t!("cli.help.conn")),
        ind(t!("cli.help.lang")),
        String::new(),
        t!("cli.help.exit_title"),
        format!("  {}", t!("cli.help.exit")),
        String::new(),
    ]
    .join("\n")
}

/// `--lang xx` and `--lang=xx` are read by [`i18n::lang_from_args`]; the commands never see them.
fn strip_lang(argv: &mut Vec<String>) {
    let mut out = Vec::with_capacity(argv.len());
    let mut it = std::mem::take(argv).into_iter();
    while let Some(a) = it.next() {
        if a == "--" {
            out.push(a);
            out.extend(it);
            break;
        }
        if a == "--lang" {
            it.next();
        } else if !a.starts_with("--lang=") {
            out.push(a);
        }
    }
    *argv = out;
}

fn main() {
    let mut argv: Vec<String> = std::env::args().skip(1).collect();
    // the language: --lang, then AXROSS_LANG, then the setting, then the system's
    let cli_lang = match i18n::lang_from_args(argv.split(|a| a == "--").next().unwrap_or(&argv)) {
        Ok(l) => l,
        Err(msg) => {
            eprintln!("axross-printer: {msg}");
            std::process::exit(2)
        }
    };
    strip_lang(&mut argv);
    axross_printer_core::init_language(cli_lang, cmd::saved_language().as_deref());
    let debug = argv.iter().any(|a| a == "--debug");
    let mut cfg = axross_printer_diag::Config::new("axross-printer", env!("CARGO_PKG_VERSION"));
    cfg.debug = debug;
    cfg.stall_after = None;
    // one variable that moves the log folder on every OS (the tests set it)
    cfg.dir = std::env::var_os("AXROSS_PRINTER_STATE_DIR").filter(|v| !v.is_empty()).map(std::path::PathBuf::from);
    cfg.targets = vec![
        "axross_printer_cli",
        "axross_printer_engine",
        "axross_printer_ipp",
        "axross_printer_raw",
        "axross_printer_usb",
        "axross_printer_discover",
    ];
    axross_printer_diag::init(cfg);
    // (mark_exit ends the run in the log before exit(): without it the exit
    // handler of the diagnostics runs after the main thread's data is gone on
    // macOS, and asking that thread's name there is a panic that aborts)
    match cmd::run(&argv) {
        Ok(code) => {
            axross_printer_diag::mark_exit(code);
            std::process::exit(code)
        }
        Err(e) => {
            out::error(&e);
            if matches!(e, Error::Usage(_)) {
                eprintln!("({})", t!("cli.msg.help_hint"));
            }
            let code = e.exit_code();
            axross_printer_diag::mark_exit(code);
            std::process::exit(code);
        }
    }
}
