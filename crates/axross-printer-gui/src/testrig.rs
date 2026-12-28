//! Test support: an App over a temporary store, fake printers on loopback,
//! and helpers that wait for the worker's answers without ever blocking
//! longer than a bound.

use crate::app::App;
use crate::worker;
use axross_printer_core::Language;
use axross_printer_core::store::{SavedPrinter, Store};
use std::time::{Duration, Instant};

pub struct Rig {
    pub dir: std::path::PathBuf,
    /// Where the check for other protocols looks (nothing, until a test says).
    pub ports: std::cell::RefCell<axross_printer_engine::upgrade::ProbePorts>,
}

impl Rig {
    pub fn new(tag: &str) -> Rig {
        // (the tests compare English texts; the language is a process-wide setting)
        axross_printer_core::use_english_for_tests();
        let dir = std::env::temp_dir().join(format!("axp-gui-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let closed = axross_printer_engine::upgrade::ProbePorts { ipps: vec![1], ipp: 1, raw: 1, lpd: 1, snmp: 1 };
        Rig { dir, ports: std::cell::RefCell::new(closed) }
    }

    pub fn store(&self) -> Store {
        Store::at(&self.dir.join("cfg"))
    }

    pub fn save(&self, name: &str, uri: &str, f: impl FnOnce(&mut SavedPrinter)) {
        let mut p = SavedPrinter {
            name: name.into(),
            uri: uri.into(),
            allow_plain_ipp: uri.starts_with("ipp://"),
            ..Default::default()
        };
        f(&mut p);
        self.store().upsert(p).unwrap();
    }

    pub fn save_raw(&self, name: &str, uri: &str, lang: Language) {
        self.save(name, uri, |p| {
            p.language = Some(lang);
            p.snmp = false;
            p.pjl = true;
        });
    }

    pub fn file(&self, name: &str, data: &[u8]) -> String {
        let p = self.dir.join(name);
        std::fs::write(&p, data).unwrap();
        p.to_string_lossy().into_owned()
    }

    pub fn app(&self, ctx: &egui::Context) -> App {
        self.app_with_fs(ctx, std::sync::Arc::new(crate::fsops::RealFs))
    }

    /// An App whose file browser reads folders through `fs`.
    pub fn app_with_fs(&self, ctx: &egui::Context, fs: std::sync::Arc<dyn crate::fsops::Fs>) -> App {
        let w = worker::start_with(ctx.clone(), self.dir.join("cfg"), self.ports.borrow().clone());
        let mut a = App::with_fs(ctx, w, self.dir.join("cfg"), fs);
        // the tests do not poll in the background unless they want to
        a.poll_every = Duration::from_secs(3600);
        a
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Wait (at most `secs`) until `cond` holds, stepping `step` every 10 ms.
pub fn until(secs: u64, mut step: impl FnMut(), mut cond: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        step();
        if cond() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

/// What one frame cost the GUI thread: its own CPU time plus the time it spent blocked (asleep, on
/// a lock, in a system call) - the wall-clock time minus the time it was ready to run but waited for
/// a CPU. A frame is slow for the user when the GUI blocks or computes; a loaded machine (the
/// sandbox's load average ran to 40 on 4 CPUs) only makes it wait for its turn, and that is not
/// the window's fault. Where the kernel does not say (anything but Linux) the wall-clock time stands.
pub struct Frame {
    wall: Instant,
    waited: Duration,
}

impl Frame {
    pub fn start() -> Frame {
        Frame { wall: Instant::now(), waited: run_queue_wait() }
    }

    /// The CPU time plus the blocked time since [`Frame::start`], on this thread.
    pub fn cost(&self) -> Duration {
        cost_of(self.wall.elapsed(), run_queue_wait().saturating_sub(self.waited))
    }
}

/// The wall-clock time of a frame without the time it was runnable but not running.
pub fn cost_of(wall: Duration, waited_for_a_cpu: Duration) -> Duration {
    wall.saturating_sub(waited_for_a_cpu)
}

/// How long this thread has been runnable but not running, in total (Linux: the second field of
/// `/proc/thread-self/schedstat`); zero where that is not known.
fn run_queue_wait() -> Duration {
    #[cfg(target_os = "linux")]
    {
        let ns = std::fs::read_to_string("/proc/thread-self/schedstat")
            .ok()
            .and_then(|t| t.split_whitespace().nth(1).and_then(|w| w.parse::<u64>().ok()));
        return Duration::from_nanos(ns.unwrap_or(0));
    }
    #[cfg(not(target_os = "linux"))]
    Duration::ZERO
}

/// The slowest frame of `step` run for `secs` (a pause of 5 ms between frames).
pub fn slowest_frame(secs: f64, mut step: impl FnMut()) -> Duration {
    let mut worst = Duration::ZERO;
    let start = Instant::now();
    while start.elapsed().as_secs_f64() < secs {
        let f = Frame::start();
        step();
        worst = worst.max(f.cost());
        std::thread::sleep(Duration::from_millis(5));
    }
    worst
}

#[cfg(test)]
mod frame_tests {
    use super::*;

    #[test]
    fn a_gui_that_blocks_is_slow_and_one_that_waits_for_a_cpu_is_not() {
        // a deliberately stalled frame (blocked in a sleep, as on a mount that does not answer)
        let worst = slowest_frame(0.0, || {});
        assert!(worst < Duration::from_millis(250));
        let f = Frame::start();
        std::thread::sleep(Duration::from_millis(300));
        assert!(f.cost() >= Duration::from_millis(250), "a blocked frame cost only {:?}", f.cost());
        let mut once = true;
        let worst = slowest_frame(0.01, || {
            if std::mem::take(&mut once) {
                std::thread::sleep(Duration::from_millis(300));
            }
        });
        assert!(worst >= Duration::from_millis(250), "the stalled GUI was not seen: {worst:?}");
        // time spent waiting for a CPU is taken off: 1 s on the wall of which 900 ms were waiting
        assert_eq!(cost_of(Duration::from_secs(1), Duration::from_millis(900)), Duration::from_millis(100));
        assert_eq!(cost_of(Duration::from_millis(10), Duration::from_secs(1)), Duration::ZERO);
    }
}
