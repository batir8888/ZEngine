//! Real-time live PCM stream source for `AudioSource` (voice chat, procedural audio).
//!
//! Main/network thread pushes interleaved `f32` samples through [`LiveWriter`] into a bounded lock-free ring buffer.
//! The audio callback pulls frames through [`LiveReader`] with zero allocations, zero locks and anti-click fade on
//! underrun (unlike file streams, an empty buffer outputs smooth silence instead of ending the voice until
//! [`LiveWriter::stop`] is called).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::ring::{Consumer, Producer, ring};
use crate::stream::READER_CHUNK_FRAMES;

/// Minimum ring capacity in samples (~85 ms at 48 kHz mono, scaled up by rate and channels).
const MIN_RING_SAMPLES: usize = 4096;
/// Default ring duration in seconds (0.5 s covers jitter spikes while keeping latency bounded).
const RING_SECONDS: f32 = 0.5;
/// Anti-click fade step per sample during underrun recovery / fade-out (32 samples).
const FADE_STEP: f32 = 1.0 / 32.0;

/// Main-thread handle to feed live PCM samples into a playing [`crate::graph::Voice`].
pub struct LiveWriter {
    ring: Producer<f32>,
    stopped: Arc<AtomicBool>,
    buffered_frames: Arc<AtomicUsize>,
    channels: usize,
}

impl LiveWriter {
    /// Pushes interleaved `f32` samples (mono if `channels == 1`, stereo if `channels == 2`).
    /// Returns the number of samples accepted into the ring buffer.
    pub fn push(&mut self, samples: &[f32]) -> usize {
        if self.stopped.load(Ordering::Acquire) || samples.is_empty() {
            return 0;
        }
        let aligned = (samples.len() / self.channels) * self.channels;
        if aligned == 0 {
            return 0;
        }
        let pushed = self.ring.push_slice(&samples[..aligned]);
        let frames = self.ring.buffered() / self.channels;
        self.buffered_frames.store(frames, Ordering::Relaxed);
        pushed
    }

    /// Approximate number of audio frames currently buffered waiting for playback.
    pub fn buffered_frames(&mut self) -> usize {
        let frames = self.ring.buffered() / self.channels;
        self.buffered_frames.store(frames, Ordering::Relaxed);
        frames
    }

    /// Signals the audio callback to drain remaining buffered samples and end the voice.
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
    }

    /// True if the audio callback has already dropped its reader.
    pub fn is_abandoned(&self) -> bool {
        self.ring.is_abandoned()
    }
}

impl Drop for LiveWriter {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
    }
}

/// Audio-callback side of a live PCM voice. Zero allocations, zero locks.
pub struct LiveReader {
    ring: Consumer<f32>,
    stopped: Arc<AtomicBool>,
    buffered_frames: Arc<AtomicUsize>,
    channels: usize,
    pub sample_rate: u32,
    cache: [[f32; 2]; READER_CHUNK_FRAMES],
    cache_pos: usize,
    cache_len: usize,
    /// Last output sample for click-free decay on underrun.
    last_frame: [f32; 2],
    /// Smooth ramp `[0.0, 1.0]` applied on recovery from underrun to avoid clicks.
    fade_gain: f32,
    in_underrun: bool,
}

impl LiveReader {
    fn refill_cache(&mut self) {
        let mut raw = [0.0f32; READER_CHUNK_FRAMES * 2];
        let want = READER_CHUNK_FRAMES * self.channels;
        let got = self.ring.pop_slice(&mut raw[..want]);
        let frames = got / self.channels;
        if self.channels == 1 {
            for i in 0..frames {
                let s = raw[i];
                self.cache[i] = [s, s];
            }
        } else {
            for i in 0..frames {
                self.cache[i] = [raw[i * 2], raw[i * 2 + 1]];
            }
        }
        self.cache_pos = 0;
        self.cache_len = frames;
        let rem_frames = (self.ring.len() / self.channels).saturating_add(frames);
        self.buffered_frames.store(rem_frames, Ordering::Relaxed);
    }

    /// Next stereo frame. Returns `None` only after [`LiveWriter::stop`] was called and all buffered frames drained.
    #[inline]
    pub fn read(&mut self) -> Option<[f32; 2]> {
        if self.cache_pos == self.cache_len {
            self.refill_cache();
        }
        if self.cache_pos < self.cache_len {
            let mut f = self.cache[self.cache_pos];
            self.cache_pos += 1;
            if self.in_underrun {
                self.fade_gain = (self.fade_gain + FADE_STEP).min(1.0);
                f[0] *= self.fade_gain;
                f[1] *= self.fade_gain;
                if self.fade_gain >= 1.0 {
                    self.in_underrun = false;
                }
            }
            self.last_frame = f;
            return Some(f);
        }
        if self.stopped.load(Ordering::Acquire) {
            return None;
        }
        // Underrun while stream is still live: decay smoothly to silence instead of clicking or stopping.
        self.in_underrun = true;
        self.fade_gain = 0.0;
        self.last_frame[0] *= 0.85;
        self.last_frame[1] *= 0.85;
        if self.last_frame[0].abs() < 1e-5 {
            self.last_frame[0] = 0.0;
        }
        if self.last_frame[1].abs() < 1e-5 {
            self.last_frame[1] = 0.0;
        }
        Some(self.last_frame)
    }

    /// Bulk read for the unity-rate fast mixing path; returns frames written and whether the stream finished.
    pub fn read_block(&mut self, out: &mut [[f32; 2]]) -> (usize, bool) {
        let mut written = 0usize;
        while written < out.len() {
            match self.read() {
                Some(f) => {
                    out[written] = f;
                    written += 1;
                }
                None => return (written, true),
            }
        }
        (written, false)
    }

    /// Discards up to `frames` buffered frames while muted/virtualized; returns true if the stream finished.
    pub fn skip(&mut self, frames: usize) -> bool {
        let mut skipped = 0usize;
        while skipped < frames {
            if self.cache_pos < self.cache_len {
                let take = (self.cache_len - self.cache_pos).min(frames - skipped);
                self.cache_pos += take;
                skipped += take;
                continue;
            }
            self.refill_cache();
            if self.cache_len == 0 {
                return self.stopped.load(Ordering::Acquire);
            }
        }
        false
    }
}

/// Creates a live PCM writer/reader pair with lock-free ring buffer sized for real-time voice streaming.
pub fn open(sample_rate: u32, channels: u16) -> (LiveWriter, LiveReader) {
    let sr = sample_rate.clamp(8000, 192_000);
    let ch = (channels as usize).clamp(1, 2);
    let cap = ((sr as f32 * RING_SECONDS) as usize * ch).max(MIN_RING_SAMPLES);
    let (tx, rx) = ring::<f32>(cap);
    let stopped = Arc::new(AtomicBool::new(false));
    let buffered_frames = Arc::new(AtomicUsize::new(0));
    let writer =
        LiveWriter { ring: tx, stopped: stopped.clone(), buffered_frames: buffered_frames.clone(), channels: ch };
    let reader = LiveReader {
        ring: rx,
        stopped,
        buffered_frames,
        channels: ch,
        sample_rate: sr,
        cache: [[0.0; 2]; READER_CHUNK_FRAMES],
        cache_pos: 0,
        cache_len: 0,
        last_frame: [0.0; 2],
        fade_gain: 1.0,
        in_underrun: false,
    };
    (writer, reader)
}
