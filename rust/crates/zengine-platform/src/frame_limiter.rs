//! Frame-rate cap. Frame slots sit on a fixed grid of deadlines, so time spent outside `wait` does not
//! stretch the period (after a long frame or a change of the rate the grid restarts). The wait sleeps
//! (std uses a high-resolution timer on Windows) and spins only the last fraction of a millisecond.

use std::time::{Duration, Instant};

#[derive(Debug, Default)]
pub struct FrameLimiter {
    deadline: Option<Instant>,
}

impl FrameLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Waits for the next frame slot; `fps <= 0` means no cap.
    pub fn wait(&mut self, fps: f64) {
        if fps <= 0.0 {
            self.deadline = None;
            return;
        }
        let period = Duration::from_secs_f64(1.0 / fps);
        let now = Instant::now();
        let deadline = match self.deadline {
            Some(d) if now.saturating_duration_since(d) <= period * 2 => d + period,
            _ => now + period,
        };
        self.deadline = Some(deadline);
        loop {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let left = deadline - now;
            if left > Duration::from_micros(800) {
                std::thread::sleep(left - Duration::from_micros(500));
            } else {
                std::hint::spin_loop();
            }
        }
    }

    pub fn reset(&mut self) {
        self.deadline = None;
    }
}
