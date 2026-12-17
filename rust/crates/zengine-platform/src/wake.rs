//! Event-driven wakeup signal for headless main loops.
//!
//! Unlike [`crate::FrameLimiter`], [`WakeSignal::wait_timeout`] never busy-spins and returns immediately when
//! another thread (an RPC connection, directory watcher, or background compiler) calls [`WakeSignal::notify`].

use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// Sticky boolean flag backed by a [`Condvar`].
#[derive(Default)]
pub struct WakeSignal {
    signaled: Mutex<bool>,
    cv: Condvar,
}

impl WakeSignal {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Marks a wakeup pending and wakes a waiting thread (sticky: a notify before `wait_timeout` is not lost).
    pub fn notify(&self) {
        let mut flag = self.signaled.lock().unwrap_or_else(|e| e.into_inner());
        *flag = true;
        self.cv.notify_one();
    }

    /// Returns a `Send + Sync` callback suitable for `Server`, `DirectoryWatcher`, or background jobs.
    pub fn waker(self: &Arc<Self>) -> Arc<dyn Fn() + Send + Sync> {
        let s = self.clone();
        Arc::new(move || s.notify())
    }

    /// Sleeps up to `timeout` until [`Self::notify`] is called. Returns `true` when woken by a notification.
    pub fn wait_timeout(&self, timeout: Duration) -> bool {
        let mut flag = self.signaled.lock().unwrap_or_else(|e| e.into_inner());
        if *flag {
            *flag = false;
            return true;
        }
        if timeout.is_zero() {
            return false;
        }
        let (mut guard, _) = self.cv.wait_timeout(flag, timeout).unwrap_or_else(|e| e.into_inner());
        let woken = *guard;
        *guard = false;
        woken
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn sticky_notify_does_not_block() {
        let w = WakeSignal::new();
        w.notify();
        let t0 = Instant::now();
        assert!(w.wait_timeout(Duration::from_secs(5)));
        assert!(t0.elapsed() < Duration::from_millis(50));
        assert!(!w.wait_timeout(Duration::ZERO));
    }

    #[test]
    fn wakes_waiter_from_other_thread() {
        let w = WakeSignal::new();
        let cb = w.waker();
        let handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            cb();
        });
        let t0 = Instant::now();
        assert!(w.wait_timeout(Duration::from_secs(5)));
        assert!(t0.elapsed() < Duration::from_secs(1));
        handle.join().unwrap();
    }
}
