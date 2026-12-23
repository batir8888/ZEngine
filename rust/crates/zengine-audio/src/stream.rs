//! Streaming voices (compressed-in-memory and streamed clips). Decoding happens off the output callback: each voice
//! has a sample ring that a [`StreamFeed`] keeps full, either on the streaming worker thread (device output) or
//! inline before each headless render. The callback side ([`StreamReader`]) pulls samples in 256-frame batches from
//! the ring into a fixed inline stereo cache (1 `Ordering::Release` per 256 frames instead of per sample).
//! Looping streams seek back to the start on the feeding side, so the reader sees one endless stream.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use zengine_core::log_warn;
use zengine_platform::JobSystem;

use crate::decode::StreamDecoder;
use crate::ring::{Consumer, Producer, ring};

/// Seconds decoded on the main thread when a voice starts (the worker takes over from there).
pub const PREFILL_SECONDS: f32 = 0.1;
/// Frames popped per batch from the lock-free ring on the audio callback thread.
pub const READER_CHUNK_FRAMES: usize = 256;
/// Bounds on adaptive worker sleep while streams are active (when idle the worker blocks on `rx.recv()`).
const WORKER_MIN_SLEEP: Duration = Duration::from_millis(4);
const WORKER_MAX_SLEEP: Duration = Duration::from_millis(40);

/// Callback side of a streaming voice.
pub struct StreamReader {
    ring: Consumer<f32>,
    /// Set by the feed after its last samples were pushed.
    ended: Arc<AtomicBool>,
    /// Set lock-free when buffered ring occupancy drops below half capacity.
    low_water: Arc<AtomicBool>,
    /// 1 or 2 (wider layouts keep their first two channels).
    channels: usize,
    pub sample_rate: u32,
    /// Inline stereo batch buffer populated in 256-frame chunks from `ring` (zero callback allocations).
    cache: [[f32; 2]; READER_CHUNK_FRAMES],
    cache_pos: usize,
    cache_len: usize,
}

impl StreamReader {
    #[inline]
    fn cached_frames(&self) -> usize {
        self.cache_len - self.cache_pos
    }

    /// At least `frames` frames can be read, or the stream ended (reads then run out at its end).
    pub fn ready(&mut self, frames: usize) -> bool {
        let have = self.cached_frames();
        if have >= frames {
            return true;
        }
        // `ended` first: once it is set, every sample of the stream is visible in the ring.
        self.ended.load(Ordering::Acquire) || self.ring.len() >= (frames - have) * self.channels
    }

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
        if self.ring.len() * 2 < self.ring.capacity() {
            self.low_water.store(true, Ordering::Release);
        }
    }

    /// The next frame as stereo; None when the ring is empty (the end, after `ready` said so).
    #[inline]
    pub fn read(&mut self) -> Option<[f32; 2]> {
        if self.cache_pos == self.cache_len {
            self.refill_cache();
            if self.cache_len == 0 {
                return None;
            }
        }
        let f = self.cache[self.cache_pos];
        self.cache_pos += 1;
        Some(f)
    }

    /// Reads up to `out.len()` stereo frames in bulk from the cached batches; returns frames read.
    pub fn read_block(&mut self, out: &mut [[f32; 2]]) -> usize {
        let mut written = 0usize;
        while written < out.len() {
            if self.cache_pos == self.cache_len {
                self.refill_cache();
                if self.cache_len == 0 {
                    break;
                }
            }
            let avail = self.cache_len - self.cache_pos;
            let take = avail.min(out.len() - written);
            out[written..written + take].copy_from_slice(&self.cache[self.cache_pos..self.cache_pos + take]);
            self.cache_pos += take;
            written += take;
        }
        written
    }

    /// Discards up to `frames` stereo frames without mixing (used for virtualized/muted voices); returns frames
    /// actually skipped.
    pub fn skip(&mut self, frames: usize) -> usize {
        let mut skipped = 0usize;
        while skipped < frames {
            if self.cache_pos == self.cache_len {
                self.refill_cache();
                if self.cache_len == 0 {
                    break;
                }
            }
            let avail = self.cache_len - self.cache_pos;
            let take = avail.min(frames - skipped);
            self.cache_pos += take;
            skipped += take;
        }
        skipped
    }
}

/// Decoding side of a streaming voice.
pub struct StreamFeed {
    decoder: Box<StreamDecoder>,
    ring: Producer<f32>,
    ended: Arc<AtomicBool>,
    low_water: Arc<AtomicBool>,
    channels: usize,
    looping: bool,
    /// Samples pushed since the last rewind (a loop that yields nothing ends instead of spinning).
    since_rewind: usize,
}

/// Splits an opened decoder with a custom ring buffer duration in seconds.
pub fn open_with_ahead(decoder: StreamDecoder, looping: bool, ahead_seconds: f32) -> (StreamReader, StreamFeed) {
    let channels = decoder.channels.clamp(1, 2);
    let sample_rate = decoder.sample_rate;
    let ahead = (sample_rate as f32 * ahead_seconds.clamp(0.1, 5.0)) as usize;
    let (tx, rx) = ring(ahead.max(4096) * channels);
    let ended = Arc::new(AtomicBool::new(false));
    let low_water = Arc::new(AtomicBool::new(false));
    let reader = StreamReader {
        ring: rx,
        ended: ended.clone(),
        low_water: low_water.clone(),
        channels,
        sample_rate,
        cache: [[0.0; 2]; READER_CHUNK_FRAMES],
        cache_pos: 0,
        cache_len: 0,
    };
    let feed =
        StreamFeed { decoder: Box::new(decoder), ring: tx, ended, low_water, channels, looping, since_rewind: 0 };
    (reader, feed)
}

impl StreamFeed {
    /// Decodes into the ring until it is full or `limit` samples were pushed. False when the feed is done: the
    /// stream ended, or the voice was dropped.
    pub fn fill(&mut self, limit: usize) -> bool {
        self.low_water.store(false, Ordering::Relaxed);
        let mut pushed = 0;
        loop {
            if self.ring.is_abandoned() {
                return false;
            }
            if self.decoder.pending().is_empty() {
                if self.decoder.refill() {
                    continue;
                }
                if self.looping && self.since_rewind > 0 && self.decoder.rewind() {
                    self.since_rewind = 0;
                    continue;
                }
                self.ended.store(true, Ordering::Release);
                return false;
            }
            let room = self.ring.free().min(limit.saturating_sub(pushed));
            let n = self.push_frames(room);
            if n == 0 {
                return true;
            }
            pushed += n;
            self.since_rewind += n;
        }
    }

    /// Buffered duration currently sitting in the ring, in seconds.
    fn buffered_seconds(&mut self) -> f32 {
        let samples = self.ring.buffered();
        let denom = (self.decoder.sample_rate.max(1) as usize * self.channels.max(1)) as f32;
        samples as f32 / denom
    }

    /// Pushes whole frames (at most `room` samples) from the decoder's pending samples; returns the samples pushed.
    fn push_frames(&mut self, room: usize) -> usize {
        let src = self.decoder.channels.max(1);
        let dst = self.channels;
        let pending = self.decoder.pending();
        let frames = (pending.len() / src).min(room / dst);
        if frames == 0 {
            // A partial frame at the end of a packet is skipped.
            let rest = pending.len();
            if rest < src {
                self.decoder.consume(rest);
            }
            return 0;
        }
        if src == dst {
            self.ring.push_slice(&pending[..frames * src]);
        } else {
            // Downmix/select first two channels in small stack batches for a single ring Release.
            let mut batch = [0.0f32; 512];
            let mut rem = frames;
            let mut off = 0usize;
            while rem > 0 {
                let take = rem.min(batch.len() / dst);
                for i in 0..take {
                    let f = &pending[(off + i) * src..];
                    batch[i * dst] = f[0];
                    if dst > 1 {
                        batch[i * dst + 1] = if src > 1 { f[1] } else { f[0] };
                    }
                }
                self.ring.push_slice(&batch[..take * dst]);
                off += take;
                rem -= take;
            }
        }
        self.decoder.consume(frames * src);
        frames * dst
    }

    /// Samples of `seconds` of this stream (for the prefill).
    pub fn samples_for(&self, seconds: f32) -> usize {
        (self.decoder.sample_rate as f32 * seconds) as usize * self.channels
    }
}

/// The feeds of the playing streams, topped up together (in parallel across `JobSystem` when >= 2 streams).
#[derive(Default)]
pub struct Streamer {
    feeds: Vec<Mutex<StreamFeed>>,
}

impl Streamer {
    pub fn add(&mut self, feed: StreamFeed) {
        self.feeds.push(Mutex::new(feed));
    }

    pub fn is_empty(&self) -> bool {
        self.feeds.is_empty()
    }

    /// Fills every ring (in parallel when >= 2 streams are active); drops feeds that are done.
    /// Returns the shortest buffered duration (in seconds) among remaining active streams.
    pub fn pump(&mut self) -> f32 {
        let n = self.feeds.len();
        if n == 0 {
            return f32::INFINITY;
        }
        if n == 1 || cfg!(target_os = "emscripten") {
            let mut min_sec = f32::INFINITY;
            self.feeds.retain_mut(|m| {
                let f = m.get_mut().unwrap_or_else(|e| e.into_inner());
                let keep = f.fill(usize::MAX);
                if keep {
                    min_sec = min_sec.min(f.buffered_seconds());
                }
                keep
            });
            return min_sec;
        }
        let alive: Vec<AtomicBool> = (0..n).map(|_| AtomicBool::new(false)).collect();
        let feeds = &self.feeds;
        JobSystem::get().parallel_for(n, |i| {
            let mut f = feeds[i].lock().unwrap_or_else(|e| e.into_inner());
            if f.fill(usize::MAX) {
                alive[i].store(true, Ordering::Relaxed);
            }
        });
        let mut idx = 0usize;
        let mut min_sec = f32::INFINITY;
        self.feeds.retain_mut(|m| {
            let keep = alive[idx].load(Ordering::Relaxed);
            idx += 1;
            if keep {
                let f = m.get_mut().unwrap_or_else(|e| e.into_inner());
                min_sec = min_sec.min(f.buffered_seconds());
            }
            keep
        });
        min_sec
    }

    fn any_low_water(&mut self) -> bool {
        self.feeds.iter_mut().any(|m| m.get_mut().unwrap_or_else(|e| e.into_inner()).low_water.load(Ordering::Acquire))
    }
}

/// Where the feeds run: inline (headless rendering pumps them) or on the streaming worker thread.
pub enum StreamHost {
    Inline(Streamer),
    Worker { tx: Option<Sender<StreamFeed>>, thread: Option<JoinHandle<()>> },
}

impl StreamHost {
    pub fn worker() -> Self {
        let (tx, rx) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("zengine-audio-stream".into())
            .spawn(move || worker(rx))
            .map_err(|e| log_warn!("Audio: streaming thread failed to start: {e}"))
            .ok();
        Self::Worker { tx: Some(tx), thread }
    }

    pub fn add(&mut self, feed: StreamFeed) {
        match self {
            StreamHost::Inline(s) => s.add(feed),
            StreamHost::Worker { tx, thread } => {
                if let Some(tx) = tx {
                    let _ = tx.send(feed);
                }
                if let Some(t) = thread {
                    t.thread().unpark();
                }
            }
        }
    }

    /// Inline host: fills every ring now (the worker does it on its own).
    pub fn pump(&mut self) {
        if let StreamHost::Inline(s) = self {
            s.pump();
        }
    }
}

impl Drop for StreamHost {
    fn drop(&mut self) {
        if let StreamHost::Worker { tx, thread } = self {
            drop(tx.take());
            if let Some(t) = thread.take() {
                t.thread().unpark();
                let _ = t.join();
            }
        }
    }
}

fn worker(rx: Receiver<StreamFeed>) {
    let mut streamer = Streamer::default();
    loop {
        if streamer.is_empty() {
            // Zero idle wakeups when no streaming voices are active.
            match rx.recv() {
                Ok(feed) => streamer.add(feed),
                Err(_) => return,
            }
        }
        loop {
            match rx.try_recv() {
                Ok(feed) => streamer.add(feed),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }
        let min_sec = streamer.pump();
        if streamer.is_empty() || streamer.any_low_water() {
            continue;
        }
        let sleep = if min_sec.is_finite() {
            Duration::from_secs_f32(
                (min_sec * 0.25).clamp(WORKER_MIN_SLEEP.as_secs_f32(), WORKER_MAX_SLEEP.as_secs_f32()),
            )
        } else {
            WORKER_MAX_SLEEP
        };
        std::thread::park_timeout(sleep);
    }
}
