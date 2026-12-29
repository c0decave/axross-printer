//! Started from a terminal the window goes to the background: the prompt
//! back at once, the window on in a session of its own; `--foreground`
//! keeps it there; `--help` never goes; a start that fails says why in the
//! terminal. The window is stood in for by AXROSS_PRINTER_FAKE_WINDOW (up at
//! once, then N seconds of nothing; debug builds only): no display needed.
//! AXROSS_PRINTER_ASSUME_TTY takes the tests' pipes for a terminal.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// A folder of the test's own, removed at its end.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("axw-detach-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn gui(home: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_axross-printer-gui"));
    c.env("HOME", home)
        .env("AXROSS_LANG", "en")
        .env("XDG_STATE_HOME", home.join("state"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("DISPLAY", ":0")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("AXROSS_PRINTER_DETACHED")
        .env_remove("AXROSS_PRINTER_READY_FD")
        .env_remove("AXROSS_PRINTER_FAKE_WINDOW")
        // (a developer's own setting must not move the log these tests look for)
        .env_remove("AXROSS_PRINTER_STATE_DIR")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    c
}

fn alive(pid: u32) -> bool {
    if cfg!(target_os = "linux") {
        return std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| !s.contains(") Z "));
    }
    // SAFETY: signal 0 only asks whether the process is there.
    unsafe { libc::kill(pid as i32, 0) == 0 }
}

/// The session a process is in.
fn session(pid: u32) -> Option<u32> {
    // SAFETY: getsid only reads.
    let sid = unsafe { libc::getsid(pid as i32) };
    u32::try_from(sid).ok()
}

fn read_pid(path: &Path) -> Option<u32> {
    // (waits for a busy machine to start the child; it does not time it)
    for _ in 0..400 {
        if let Ok(t) = std::fs::read_to_string(path)
            && let Ok(pid) = t.trim().parse()
        {
            return Some(pid);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    None
}

/// The stand-in window exists in debug builds only.
fn fake_window_built() -> bool {
    if !cfg!(debug_assertions) {
        eprintln!("a release build has no stand-in window: skipped");
    }
    cfg!(debug_assertions)
}

#[test]
fn from_a_terminal_the_parent_returns_and_the_window_lives_on() {
    if !fake_window_built() {
        return;
    }
    let home = Scratch::new("bg");
    let pidfile = home.0.join("pid");
    let started = Instant::now();
    let out = gui(&home.0)
        .env("AXROSS_PRINTER_ASSUME_TTY", "1")
        .env("AXROSS_PRINTER_FAKE_WINDOW", "20")
        .env("AXROSS_PRINTER_FAKE_PIDFILE", &pidfile)
        .output()
        .unwrap();
    let took = started.elapsed();
    assert!(out.status.success(), "{out:?}");
    // (the window stays 20 s: back long before, the parent did not wait
    // for it - with room for a busy machine)
    assert!(took < Duration::from_secs(8), "the prompt came back after {took:?}");
    let pid = read_pid(&pidfile).expect("no window started");
    assert_ne!(pid, std::process::id());
    assert!(alive(pid), "the window ended with its parent");
    assert_eq!(session(pid), Some(pid), "not a session of its own");
    // (its output goes to the log, 0600)
    let log = home.0.join("state/axross-printer/detached.log");
    let mode = std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&log).unwrap().permissions());
    assert_eq!(mode & 0o777, 0o600);
    // SAFETY: a signal to the pid of the child this test started.
    unsafe {
        libc::kill(pid as i32, libc::SIGTERM);
    }
}

#[test]
fn the_state_dir_variable_moves_the_log_of_a_detached_window() {
    if !fake_window_built() {
        return;
    }
    let home = Scratch::new("statedir");
    let pidfile = home.0.join("pid");
    let moved = home.0.join("elsewhere");
    let out = gui(&home.0)
        .env("AXROSS_PRINTER_STATE_DIR", &moved)
        .env("AXROSS_PRINTER_ASSUME_TTY", "1")
        .env("AXROSS_PRINTER_FAKE_WINDOW", "20")
        .env("AXROSS_PRINTER_FAKE_PIDFILE", &pidfile)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let pid = read_pid(&pidfile).expect("no window started");
    assert!(moved.join("detached.log").exists(), "the log is where the one variable says");
    assert!(!home.0.join("state/axross-printer/detached.log").exists());
    // SAFETY: a signal to the pid of the child this test started.
    unsafe {
        libc::kill(pid as i32, libc::SIGTERM);
    }
}

#[test]
fn a_start_that_fails_after_the_log_is_up_ends_the_run_in_the_log() {
    // no configuration folder can be found: the window says so and exits 1 - through mark_exit,
    // so the log shows a clean end and crash.log stays empty
    let home = Scratch::new("exitmark");
    let state = home.0.join("st");
    let out = gui(&home.0)
        .arg("--foreground")
        .env("AXROSS_PRINTER_STATE_DIR", &state)
        .env_remove("HOME")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("AXROSS_PRINTER_CONFIG_DIR")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("no home folder"), "{out:?}");
    let mut text = String::new();
    for e in std::fs::read_dir(&state).unwrap().flatten() {
        if e.path().extension().is_some_and(|x| x == "log") {
            text.push_str(&std::fs::read_to_string(e.path()).unwrap_or_default());
        }
    }
    assert!(text.contains("exited normally (code 1)"), "{text}");
    assert!(!state.join("crash.log").exists() || std::fs::metadata(state.join("crash.log")).unwrap().len() == 0);
}

#[test]
fn foreground_stays_in_the_terminal() {
    if !fake_window_built() {
        return;
    }
    let home = Scratch::new("fg");
    for flag in ["--foreground", "-F"] {
        let started = Instant::now();
        let out = gui(&home.0)
            .arg(flag)
            .env("AXROSS_PRINTER_ASSUME_TTY", "1")
            .env("AXROSS_PRINTER_FAKE_WINDOW", "2")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        assert!(started.elapsed() >= Duration::from_secs(2), "{flag}: it went to the background");
    }
}

#[test]
fn not_from_a_terminal_it_just_runs() {
    if !fake_window_built() {
        return;
    }
    let home = Scratch::new("notty");
    let started = Instant::now();
    let out = gui(&home.0).env("AXROSS_PRINTER_FAKE_WINDOW", "2").output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(started.elapsed() >= Duration::from_secs(2), "it went to the background");
}

#[test]
fn help_never_goes_to_the_background() {
    let home = Scratch::new("help");
    let pidfile = home.0.join("pid");
    let out = gui(&home.0)
        .arg("--help")
        .env("AXROSS_PRINTER_ASSUME_TTY", "1")
        .env("AXROSS_PRINTER_FAKE_WINDOW", "5")
        .env("AXROSS_PRINTER_FAKE_PIDFILE", &pidfile)
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("--foreground"), "{out:?}");
    std::thread::sleep(Duration::from_millis(300));
    assert!(!pidfile.exists(), "a window was started");
}

// (DISPLAY means nothing to a macOS window, which would start)
#[cfg(target_os = "linux")]
#[test]
fn a_start_that_fails_says_why_in_the_terminal() {
    // (a display nobody serves: the child ends at once - its parent prints
    // what it wrote and ends with 1)
    let home = Scratch::new("fail");
    let out = gui(&home.0).env("AXROSS_PRINTER_ASSUME_TTY", "1").env("DISPLAY", ":7391").output().unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("could not start"), "{err}");
    assert!(err.contains("detached.log"), "{err}");
}
