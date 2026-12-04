//! GPU timers on the engine's own backends (backlog G-1): the `"GPU.<pass>"` tracks of [`crate::capture::GpuTimers`], from
//! timestamps a list writes anywhere between its commands. Results are read once the list's fence has passed.

use super::{OwnBackend, OwnCommandList, OwnDevice};
use crate::capture::{QUERIES, SLOTS, add_timing, publish_timings};
use crate::rhi::BufferUsage;

/// The queries of one list and where their results go.
struct Slot<B: OwnBackend> {
    heap: B::TimestampHeap,
    readback: B::Buffer,
    /// (track, begin query) of the spans timed in this slot.
    spans: Vec<(&'static str, u32)>,
    /// The fence of the list that wrote the slot, until its results are read.
    fence: Option<u64>,
}

pub(super) struct Timers<B: OwnBackend> {
    slots: Vec<Slot<B>>,
    /// The slot taking this list's spans (None: every slot still in flight).
    current: Option<usize>,
    /// Milliseconds per tick.
    tick_ms: f64,
    /// Results harvested last, per track (milliseconds).
    pub(super) last: Vec<(&'static str, f64)>,
    /// Accumulated GPU work time and rendered frame count since the last [`Self::take_gpu_time`].
    gpu_ms: std::cell::Cell<f64>,
    gpu_frames: std::cell::Cell<u32>,
}

/// The end query of a span [`Timers::begin`] started.
pub(super) type Span = Option<u32>;

impl<B: OwnBackend> Timers<B> {
    pub(super) fn new(device: &B::Device) -> Timers<B> {
        let frequency = device.timestamp_frequency().unwrap_or(0);
        let slot = || -> Result<Slot<B>, String> {
            Ok(Slot {
                heap: device.create_timestamps(QUERIES)?,
                readback: device.create_buffer(QUERIES as u64 * 8, BufferUsage::MAP_READ)?,
                spans: Vec::new(),
                fence: None,
            })
        };
        let slots = (0..SLOTS).filter(|_| frequency > 0).map(|_| slot()).collect::<Result<Vec<_>, _>>();
        Timers {
            slots: slots.unwrap_or_default(),
            current: None,
            tick_ms: 1000.0 / frequency.max(1) as f64,
            last: Vec::new(),
            gpu_ms: std::cell::Cell::new(0.0),
            gpu_frames: std::cell::Cell::new(0),
        }
    }

    pub(super) fn available(&self) -> bool {
        !self.slots.is_empty()
    }

    /// Starts a span of `list` on `track`; None when it goes untimed.
    pub(super) fn begin(&mut self, list: &mut B::CommandList, track: &'static str) -> Span {
        if self.current.is_none() {
            self.current = self.slots.iter().position(|s| s.fence.is_none() && s.spans.is_empty());
        }
        let slot = &mut self.slots[self.current?];
        let begin = slot.spans.len() as u32 * 2;
        if begin + 2 > QUERIES {
            return None;
        }
        slot.spans.push((track, begin));
        list.write_timestamp(&slot.heap, begin);
        Some(begin + 1)
    }

    pub(super) fn end(&mut self, list: &mut B::CommandList, span: Span) {
        if let (Some(end), Some(i)) = (span, self.current) {
            list.write_timestamp(&self.slots[i].heap, end);
        }
    }

    /// Resolves the spans of `list` (call before submitting it).
    pub(super) fn resolve(&mut self, list: &mut B::CommandList) {
        if let Some(i) = self.current {
            let slot = &self.slots[i];
            list.resolve_timestamps(&slot.heap, slot.spans.len() as u32 * 2, &slot.readback);
        }
    }

    /// The list of the spans was submitted, with `fence`.
    pub(super) fn submitted(&mut self, fence: u64) {
        if let Some(i) = self.current.take() {
            self.slots[i].fence = Some(fence);
        }
    }

    /// The list of the spans will not be submitted: nothing wrote their queries.
    pub(super) fn discard(&mut self) {
        if let Some(i) = self.current.take() {
            self.slots[i].spans.clear();
        }
    }

    /// Last harvested GPU duration in milliseconds for `track`, if available.
    pub(super) fn last_ms(&self, track: &str) -> Option<f64> {
        self.last.iter().find(|(t, _)| *t == track).map(|(_, ms)| *ms)
    }

    /// Returns accumulated GPU frame time `(total_ms, frames)` since the last call, or `None` if no frames completed.
    pub(super) fn take_gpu_time(&self) -> Option<(f32, u32)> {
        let frames = self.gpu_frames.get();
        if frames == 0 {
            return None;
        }
        self.gpu_frames.set(0);
        Some((self.gpu_ms.replace(0.0) as f32, frames))
    }

    /// Adds the results that arrived to the profiler (`wait`: block until every slot in flight is done).
    pub(super) fn harvest(&mut self, device: &B::Device, wait: bool) {
        let mut out = Vec::new();
        for slot in &mut self.slots {
            let Some(fence) = slot.fence else { continue };
            if wait && device.wait(fence).is_err() || !device.reached(fence) {
                continue;
            }
            if !slot.spans.is_empty()
                && let Ok(bytes) = device.read_buffer_now(&slot.readback)
            {
                let tick = |i: u32| u64::from_le_bytes(bytes[i as usize * 8..][..8].try_into().expect("8 bytes"));
                let (mut min_t0, mut max_t1, mut has_main) = (u64::MAX, 0u64, false);
                for &(track, begin) in &slot.spans {
                    let (t0, t1) = (tick(begin), tick(begin + 1));
                    if t1 >= t0 {
                        add_timing(&mut out, track, (t1 - t0) as f64 * self.tick_ms);
                        min_t0 = min_t0.min(t0);
                        max_t1 = max_t1.max(t1);
                    }
                    if track == "GPU.Main" {
                        has_main = true;
                    }
                }
                if min_t0 != u64::MAX && max_t1 >= min_t0 {
                    self.gpu_ms.set(self.gpu_ms.get() + (max_t1 - min_t0) as f64 * self.tick_ms);
                }
                if has_main {
                    self.gpu_frames.set(self.gpu_frames.get() + 1);
                }
            }
            slot.spans.clear();
            slot.fence = None;
        }
        publish_timings(out, &mut self.last);
    }
}
