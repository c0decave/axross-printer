//! Cancel tokens and deadlines: every network, USB and render call gets one,
//! so a GUI worker can always be told to stop (docs/DESIGN.md 0).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// A point in time after which an operation gives up.
#[derive(Clone, Copy, Debug)]
pub struct Deadline(Instant);

impl Deadline {
    pub fn after(d: Duration) -> Self {
        Deadline(Instant::now() + d)
    }
    pub fn remaining(&self) -> Duration {
        self.0.saturating_duration_since(Instant::now())
    }
    pub fn expired(&self) -> bool {
        Instant::now() >= self.0
    }
    /// The smaller of `step` and what is left; at least 1 ms so a socket
    /// timeout is never zero (which means "forever").
    pub fn slice(&self, step: Duration) -> Duration {
        self.remaining().min(step).max(Duration::from_millis(1))
    }
}
