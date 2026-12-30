//! Dynamic resolution: the scale of the scenes follows the GPU's measured frame time so that the game keeps 60 FPS
//! on weak GPUs (`dynamicResolution` in Project Settings).

/// The frame time the scale aims at: 60 FPS whatever the display's refresh rate (a 144 Hz panel would push the
/// scale to the floor).
const TARGET_MS: f32 = 1000.0 / 60.0;
/// The lowest scale it goes to (the project's `renderScale` when that is lower).
pub const MIN_SCALE: f32 = 0.5;
/// Scales are multiples of this: every new size makes a new low-resolution target.
const STEP: f32 = 0.05;
/// Frames measured per decision.
const WINDOW: u32 = 30;
/// Frames not measured at the start: loading and the first frames of the shaders are slow.
const WARMUP: u32 = 120;
/// Calls after a change that wait at most for the frames drawn before it (when frames are not all measured).
const SETTLE_MAX: u64 = 120;
/// A frame counts at most this many target frames: one hitch does not move the scale.
const MAX_FRAME: f32 = 6.0;

/// The scale of the scenes, from the GPU's frame times.
#[derive(Debug, Default)]
pub struct DynamicResolution {
    scale: Option<f32>,
    /// Calls (frames drawn) and frames finished so far.
    drawn: u64,
    finished: u64,
    /// The frames drawn before the last change: until they finish, the measurements are of the old scale (a
    /// browser can queue many frames).
    settle: u64,
    /// The time and number of the frames of this window.
    sum_ms: f32,
    frames: u32,
    /// Windows in a row over the target.
    over: u32,
    /// The scale and time before the last step down, until the window after it says whether the step paid.
    stepped_from: Option<(f32, f32)>,
    /// A scale it does not go under (a step down from it did not pay), and the time measured at it then.
    floor: Option<(f32, f32)>,
}

impl DynamicResolution {
    /// The scale to draw the next frame at, at most `max`, given the GPU time of the frames it finished since the
    /// last call (milliseconds in all, frames). Without measurements it stays at `max`.
    pub fn update(&mut self, gpu: Option<(f32, u32)>, max: f32) -> f32 {
        let max = max.clamp(0.25, 1.0);
        let scale = self.scale.map_or(max, |s| s.min(max));
        self.scale = Some(scale);
        self.drawn += 1;
        let Some((ms, frames)) = gpu.filter(|&(_, n)| n > 0) else { return scale };
        self.finished += frames as u64;
        if self.finished <= WARMUP as u64 || (self.finished <= self.settle && self.drawn <= self.settle + SETTLE_MAX) {
            return scale;
        }
        self.sum_ms += (ms / frames as f32).min(TARGET_MS * MAX_FRAME) * frames as f32;
        self.frames += frames;
        if self.frames < WINDOW {
            return scale;
        }
        let mean = self.sum_ms / self.frames as f32;
        (self.sum_ms, self.frames) = (0.0, 0);
        let next = self.decide(scale, mean, max);
        if (next - scale).abs() > 1e-4 {
            zengine_core::log_info!("Dynamic resolution: scale {next:.2} (GPU {mean:.1} ms per frame at {scale:.2})");
            self.scale = Some(next);
            self.settle = self.drawn;
        }
        self.scale.unwrap_or(max)
    }

    fn decide(&mut self, scale: f32, mean: f32, max: f32) -> f32 {
        // A heavier scene than when a step down did not pay: try again.
        if self.floor.is_some_and(|(_, ms)| mean > ms * 1.3) {
            self.floor = None;
        }
        if let Some((from, from_ms)) = self.stepped_from.take() {
            // The time that grows with the pixels should have shrunk as the square of the scale. Much less means
            // the frame's time is mostly not the pixels' (passes at full size, the CPU): the step only cost detail.
            let expected = from_ms * (1.0 - (scale / from).powi(2));
            if from_ms - mean < expected * 0.5 {
                self.floor = Some((from, from_ms));
                self.over = 0;
                return from;
            }
        }
        let lowest = MIN_SCALE.min(max).max(self.floor.map_or(0.0, |(s, _)| s));
        if mean > TARGET_MS * 1.05 {
            self.over += 1;
            if self.over < 2 || scale <= lowest + 1e-4 {
                return scale;
            }
            self.over = 0;
            // The GPU's time grows about as the pixels, the square of the scale: aim a little under the target, at
            // most four steps at once.
            let aim = (scale * (TARGET_MS * 0.9 / mean).sqrt() / STEP).floor() * STEP;
            let next = aim.max(scale - 4.0 * STEP).clamp(lowest, max);
            if next < scale - 1e-4 {
                self.stepped_from = Some((scale, mean));
            }
            return next;
        }
        self.over = 0;
        if mean < TARGET_MS * 0.7 {
            // One step up costs at most ~1.2x the time (at the floor), so this does not swing back.
            return (((scale / STEP).round() + 1.0) * STEP).min(max);
        }
        scale
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `frames` frames of a GPU whose time is `fixed + per_pixel * scale²` and returns the scales.
    fn run(d: &mut DynamicResolution, frames: usize, fixed: f32, per_pixel: f32, max: f32) -> Vec<f32> {
        let mut scale = d.update(None, max);
        (0..frames)
            .map(|_| {
                scale = d.update(Some((fixed + per_pixel * scale * scale, 1)), max);
                scale
            })
            .collect()
    }

    #[test]
    fn without_measurements_the_scale_stays_at_the_maximum() {
        let mut d = DynamicResolution::default();
        assert_eq!(d.update(None, 1.0), 1.0);
        assert_eq!(d.update(None, 0.8), 0.8);
        assert_eq!(d.update(None, 0.9), 0.8);
    }

    #[test]
    fn a_fast_gpu_keeps_the_full_scale() {
        let mut d = DynamicResolution::default();
        assert!(run(&mut d, 600, 1.0, 5.0, 1.0).iter().all(|&s| s == 1.0));
    }

    #[test]
    fn a_slow_gpu_settles_under_the_target_without_swinging() {
        // Mostly the pixels' time: ~18.5 ms at full scale.
        let mut d = DynamicResolution::default();
        let scales = run(&mut d, 1200, 1.5, 17.0, 1.0);
        let last = *scales.last().unwrap();
        assert!(1.5 + 17.0 * last * last <= TARGET_MS * 1.05, "{last}");
        assert!(last >= 0.85, "{last}");
        let changes = scales.array_windows().filter(|&[a, b]| a != b).count();
        assert!(changes <= 3, "{changes} changes: {scales:?}");
    }

    #[test]
    fn a_very_slow_gpu_stops_at_the_floor() {
        let mut d = DynamicResolution::default();
        let scales = run(&mut d, 2000, 10.0, 60.0, 1.0);
        assert_eq!(*scales.last().unwrap(), MIN_SCALE);
        assert!(scales.iter().all(|&s| s >= MIN_SCALE));
    }

    #[test]
    fn the_scale_comes_back_when_the_gpu_has_room() {
        let mut d = DynamicResolution::default();
        run(&mut d, 600, 10.0, 60.0, 1.0);
        let scales = run(&mut d, 2000, 1.0, 5.0, 1.0);
        assert_eq!(*scales.last().unwrap(), 1.0);
    }

    #[test]
    fn the_project_scale_is_the_ceiling() {
        let mut d = DynamicResolution::default();
        assert!(run(&mut d, 600, 1.0, 5.0, 0.7).iter().all(|&s| s <= 0.7));
        let mut d = DynamicResolution::default();
        assert_eq!(*run(&mut d, 2000, 10.0, 60.0, 0.4).last().unwrap(), 0.4);
    }

    #[test]
    fn a_frame_time_that_is_not_the_pixels_keeps_the_full_scale() {
        // Norilsk at 1440p on Intel UHD in the web: ~17 ms at full scale, ~15.7 at half.
        let mut d = DynamicResolution::default();
        let scales = run(&mut d, 2000, 13.0, 5.0, 1.0);
        assert!(scales[1000..].iter().all(|&s| s == 1.0), "{:?}", &scales[1000..]);
    }

    #[test]
    fn a_hitch_while_loading_does_not_lower_the_scale() {
        let mut d = DynamicResolution::default();
        run(&mut d, 60, 40.0, 0.0, 1.0);
        let scales = run(&mut d, 2000, 13.0, 5.0, 1.0);
        assert!(*scales.last().unwrap() >= 0.85, "{:?}", scales.last());
        // A single slow window later does not either.
        let mut d = DynamicResolution::default();
        run(&mut d, 300, 1.0, 5.0, 1.0);
        let mut scales = run(&mut d, 30, 40.0, 0.0, 1.0);
        scales.extend(run(&mut d, 300, 1.0, 5.0, 1.0));
        assert!(scales.iter().all(|&s| s == 1.0));
    }

    #[test]
    fn frames_queued_behind_the_gpu_are_not_taken_for_the_new_scale() {
        // A browser without VSync queued ~25 frames: each measurement is of the frame drawn 25 calls before.
        let mut d = DynamicResolution::default();
        let mut queue = std::collections::VecDeque::from(vec![None; 25]);
        let mut scale = 1.0;
        let mut changes = 0;
        for _ in 0..3000 {
            queue.push_back(Some(scale));
            let drawn_at = queue.pop_front().unwrap();
            let next = d.update(drawn_at.map(|s: f32| (1.5 + 30.0 * s * s, 1)), 1.0);
            changes += (next != scale) as u32;
            scale = next;
        }
        assert!(1.5 + 30.0 * scale * scale <= TARGET_MS * 1.05, "{scale}");
        assert!(scale >= 0.65, "{scale}");
        assert!(changes <= 3, "{changes}");
    }

    #[test]
    fn frames_finished_together_count_as_their_average() {
        let mut d = DynamicResolution::default();
        let mut scale = 1.0;
        for i in 0..2000 {
            // Two frames at 20 ms each, reported as one 40 ms batch every other call.
            let gpu = (i % 2 == 0).then_some((2.0 * (1.5 + 18.5 * scale * scale), 2));
            scale = d.update(gpu, 1.0);
        }
        assert!(scale < 1.0 && 1.5 + 18.5 * scale * scale <= TARGET_MS * 1.05, "{scale}");
        assert!(scale >= 0.85, "{scale}");
    }
}
