//! `axross-printer-gui --self-test`: what the updater runs on a new program before it replaces the
//! running one - it says that the program starts here (no window, no display needed) and nothing else.

use std::process::{Command, Stdio};

#[test]
fn the_self_test_answers_as_the_updater_expects() {
    let dir = std::env::temp_dir().join(format!("axp-gui-selftest-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_axross-printer-gui"))
        .arg("--self-test")
        .env("HOME", &dir)
        .env("USERPROFILE", &dir)
        .env("AXROSS_PRINTER_STATE_DIR", dir.join("state"))
        .env("AXROSS_LANG", "en")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(
        String::from_utf8_lossy(&o.stdout).trim(),
        format!("axross-printer-gui {} ok", env!("CARGO_PKG_VERSION"))
    );
}

/// After `--` come file names: `--lang` there chooses no language and needs no value.
#[test]
fn after_two_dashes_lang_is_a_file_name() {
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_axross-printer-gui"))
        .args(["--self-test", "--", "--lang"])
        .env("AXROSS_LANG", "en")
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}
