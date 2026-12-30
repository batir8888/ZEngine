//! GPU timers on the engine's own backends: the `"GPU.<pass>"` tracks correlated directly with the submitting CPU
//! frame id, plus automatic PIX / RenderDoc / Nsight / RGP debug event markers around every timed pass.

use super::{OwnCommandList, OwnDevice, RenderBackend};
use crate::capture::{QUERIES, SLOTS, add_timing, publish_slot_timings};
use crate::rhi::BufferUsage;

/// The queries of one list and where their results go.
struct Slot<B: RenderBackend> {
    heap: B::TimestampHeap,
    readback: B::Buffer,
    /// (track, begin query, cpu_start_us) of the spans timed in this slot.
    spans: Vec<(&'static str, u32, f64)>,
    /// Profiler frame index active when this slot started recording.
    frame_id: u64,
    /// The fence of the list that wrote the slot, until its results are read.
    fence: Option<u64>,
}

pub(super) struct Timers<B: RenderBackend> {
    slots: Vec<Slot<B>>,
    /// The slot taking this list's spans (None: every slot still in flight).
    current: Option<usize>,
    /// Milliseconds per tick.
    tick_ms: f64,
    /// Results harvested last, per track (milliseconds).
    pub(super) last: Vec<(&'static str, f64)>,
    slot_out: Vec<(&'static str, f64, f64, f64)>,
    /// Accumulated GPU work time and rendered frame count since the last [`Self::take_gpu_time`].
    gpu_ms: std::cell::Cell<f64>,
    gpu_frames: std::cell::Cell<u32>,
}

/// Active timer/debug-event span returned by [`Timers::begin`]; `None` means no debug event or query was started.
pub(super) struct ActiveSpan {
    end_query: Option<u32>,
}

pub(super) type Span = Option<ActiveSpan>;

impl<B: RenderBackend> Timers<B> {
    pub(super) fn new(device: &B::Device) -> Timers<B> {
        let frequency = device.timestamp_frequency().unwrap_or(0);
        let slot = || -> Result<Slot<B>, String> {
            Ok(Slot {
                heap: device.create_timestamps(QUERIES)?,
                readback: device.create_buffer(QUERIES as u64 * 8, BufferUsage::MAP_READ)?,
                spans: Vec::new(),
                frame_id: 0,
                fence: None,
            })
        };
        let slots = (0..SLOTS).filter(|_| frequency > 0).map(|_| slot()).collect::<Result<Vec<_>, _>>();
        Timers {
            slots: slots.unwrap_or_default(),
            current: None,
            tick_ms: 1000.0 / frequency.max(1) as f64,
            last: Vec::new(),
            slot_out: Vec::new(),
            gpu_ms: std::cell::Cell::new(0.0),
            gpu_frames: std::cell::Cell::new(0),
        }
    }

    pub(super) fn available(&self) -> bool {
        !self.slots.is_empty()
    }

    /// Starts a span of `list` on `track`, emits a GPU debug event label for RenderDoc/PIX/Nsight, and records the
    /// submitting profiler frame id.
    pub(super) fn begin(&mut self, list: &mut B::CommandList, track: &'static str) -> Span {
        list.begin_debug_event(track);
        let mut end_query = None;
        if zengine_platform::profiler::gpu_timing_enabled() {
            if self.current.is_none() {
                self.current = self.slots.iter().position(|s| s.fence.is_none() && s.spans.is_empty());
                if let Some(i) = self.current {
                    self.slots[i].frame_id = zengine_platform::profiler::Profiler::get().current_frame();
                }
            }
            if let Some(i) = self.current {
                let slot = &mut self.slots[i];
                let begin = slot.spans.len() as u32 * 2;
                if begin + 2 <= QUERIES {
                    slot.spans.push((track, begin, zengine_platform::profiler::now_us()));
                    list.write_timestamp(&slot.heap, begin);
                    end_query = Some(begin + 1);
                }
            }
        }
        Some(ActiveSpan { end_query })
    }

    pub(super) fn end(&mut self, list: &mut B::CommandList, span: Span) {
        let Some(active) = span else { return };
        if let (Some(end), Some(i)) = (active.end_query, self.current) {
            list.write_timestamp(&self.slots[i].heap, end);
        }
        list.end_debug_event();
    }

    /// Resolves the spans of `list` (call before submitting it).
    pub(super) fn resolve(&mut self, list: &mut B::CommandList) {
        if let Some(i) = self.current {
            let slot = &self.slots[i];
            if !slot.spans.is_empty() {
                list.resolve_timestamps(&slot.heap, slot.spans.len() as u32 * 2, &slot.readback);
            }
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

    /// Adds the results that arrived to the profiler, correlating each slot with its original `frame_id`.
    pub(super) fn harvest(&mut self, device: &B::Device, wait: bool) {
        let mut fresh = false;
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
                self.slot_out.clear();
                for &(track, begin, start_us) in &slot.spans {
                    let (t0, t1) = (tick(begin), tick(begin + 1));
                    if t1 >= t0 {
                        let ms = (t1 - t0) as f64 * self.tick_ms;
                        let dur_us = ms * 1000.0;
                        self.slot_out.push((track, ms, start_us, dur_us));
                        if !fresh {
                            self.last.clear();
                            fresh = true;
                        }
                        add_timing(&mut self.last, track, ms);
                        min_t0 = min_t0.min(t0);
                        max_t1 = max_t1.max(t1);
                    }
                    if track == "GPU.Main" {
                        has_main = true;
                    }
                }
                publish_slot_timings(slot.frame_id, &self.slot_out);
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
    }
}
