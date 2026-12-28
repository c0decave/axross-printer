//! SIGTERM and SIGINT (a logout, `kill`, Ctrl+C in the terminal it runs in) close the window as its
//! close button does, without the question about print jobs: the run ends in the log as a clean exit
//! (main marks it), not as a process cut off. Jobs that are not finished are logged by name (warn), and
//! kept for the next start, which says so (interrupted.rs). Asked a second time, the program ends at
//! once, and then nothing can be noted.

#[cfg(unix)]
static ASKED_TO_END: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether SIGTERM or SIGINT asked the program to end (its close then asks nothing).
pub(crate) fn ended_by_signal() -> bool {
    #[cfg(unix)]
    return ASKED_TO_END.load(std::sync::atomic::Ordering::SeqCst);
    #[cfg(not(unix))]
    false
}

#[cfg(unix)]
extern "C" fn asked_to_end(_: libc::c_int) {
    // (asked a second time - the window not closing: ended at once)
    if ASKED_TO_END.swap(true, std::sync::atomic::Ordering::SeqCst) {
        // SAFETY: _exit is async-signal-safe
        unsafe { libc::_exit(130) };
    }
}

/// Install the handlers and the thread that turns the flag into a close of the window.
#[cfg(unix)]
pub fn close_on_signals(ctx: &egui::Context) {
    let handler = asked_to_end as extern "C" fn(libc::c_int) as libc::sighandler_t;
    // SAFETY: the handler only stores to an atomic (or _exits)
    unsafe {
        libc::signal(libc::SIGTERM, handler);
        libc::signal(libc::SIGINT, handler);
    }
    let ctx = ctx.clone();
    let _ = std::thread::Builder::new().name("axp-signals".into()).spawn(move || {
        loop {
            std::thread::sleep(std::time::Duration::from_millis(100));
            if ASKED_TO_END.load(std::sync::atomic::Ordering::SeqCst) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                ctx.request_repaint();
                // (asked again each second, should a frame not come)
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
        }
    });
}

#[cfg(not(unix))]
pub fn close_on_signals(_ctx: &egui::Context) {}
