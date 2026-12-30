//! The first start of an updated window, the real program run from a folder of its own (as a
//! downloaded one): without a display nothing is rolled back; rolled back from a terminal, the start
//! is not reported as failed. Linux x86-64 only: elsewhere the copy is not one the updater replaces,
//! or a display is not asked for.
#![cfg(all(target_os = "linux", target_arch = "x86_64", feature = "updater"))]

use axross_printer_update::testing::write_script;
use std::path::PathBuf;
use std::process::{Command, Stdio};

struct Installed {
    dir: PathBuf,
}

impl Installed {
    /// The program in a folder of its own, its first start begun and never ended, the old one beside it.
    fn new(name: &str) -> Installed {
        let dir = std::env::temp_dir().join(format!("axp-first-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let it = Installed { dir };
        // (copied by a process of its own, as the script is written: see `write_script`)
        let copied = Command::new("cp").arg(env!("CARGO_BIN_EXE_axross-printer-gui")).arg(it.program()).status();
        assert!(copied.unwrap().success());
        write_script(&it.beside(".previous"), "exit 0");
        std::fs::write(it.beside(".first-start"), format!("{}\nstarting\n", env!("CARGO_PKG_VERSION"))).unwrap();
        it
    }

    fn program(&self) -> PathBuf {
        self.dir.join("axross-printer-gui")
    }

    fn beside(&self, suffix: &str) -> PathBuf {
        self.dir.join(format!("axross-printer-gui{suffix}"))
    }

    fn command(&self) -> Command {
        let mut c = Command::new(self.program());
        c.env("HOME", &self.dir)
            .env("XDG_STATE_HOME", self.dir.join("state"))
            .env("XDG_CONFIG_HOME", self.dir.join("config"))
            .env("XDG_CACHE_HOME", self.dir.join("cache"))
            .env("AXROSS_LANG", "en")
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("WAYLAND_SOCKET")
            .env_remove("APPIMAGE")
            .env_remove("APPDIR")
            .env_remove("AXROSS_PRINTER_DETACHED")
            .env_remove("AXROSS_PRINTER_READY_FD")
            .env_remove("AXROSS_PRINTER_FAKE_WINDOW")
            .env_remove("AXROSS_PRINTER_STATE_DIR")
            .env_remove("AXROSS_PRINTER_CONFIG_DIR")
            .stdin(Stdio::null());
        c
    }
}

impl Drop for Installed {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn a_start_without_a_display_rolls_nothing_back() {
    let it = Installed::new("headless");
    let out = it.command().arg("--foreground").output().unwrap();
    assert!(!out.status.success(), "a window without a display");
    assert!(it.beside(".previous").exists(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(it.beside(".first-start").exists());
    assert!(!it.beside(".refused").exists());
}

#[test]
fn a_rolled_back_start_from_a_terminal_is_not_reported_as_failed() {
    let it = Installed::new("terminal");
    let out = it.command().env("DISPLAY", ":0").env("AXROSS_PRINTER_ASSUME_TTY", "1").output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    assert_eq!(std::fs::read_to_string(it.program()).unwrap_or_default(), "#!/bin/sh\nexit 0\n", "{said}");
    assert!(out.status.success(), "{said}");
}
