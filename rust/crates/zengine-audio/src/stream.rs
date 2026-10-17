//! Streaming voices (compressed-in-memory and streamed clips). Decoding happens off the output callback: each voice
//! has a sample ring that a [`StreamFeed`] keeps full, either on the streaming worker thread (device output) or
//! inline before each headless render. The callback side ([`StreamReader`]) only copies samples out of the ring.
//! Looping streams seek back to the start on the feeding side, so the reader sees one endless stream.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread::JoinHandle;
use std::time::Duration;

use zengine_core::log_warn;

use crate::decode::StreamDecoder;
use crate::ring::{Consumer, Producer, ring};

/// Seconds of decoded audio buffered ahead per voice.
const AHEAD_SECONDS: f32 = 0.5;
/// Seconds decoded on the main thread when a voice starts (the worker takes over from there).
pub const PREFILL_SECONDS: f32 = 0.1;
/// How often the worker tops the rings up (well under `AHEAD_SECONDS`).
const WORKER_PERIOD: Duration = Duration::from_millis(5);

/// Callback side of a streaming voice.
pub struct StreamReader {
    ring: Consumer<f32>,
    /// Set by the feed after its last samples were pushed.
    ended: Arc<AtomicBool>,
    /// 1 or 2 (wider layouts keep their first two channels).
    channels: usize,
    pub sample_rate: u32,
}

impl StreamReader {
    /// At least `frames` frames can be read, or the stream ended (reads then run out at its end).
    pub fn ready(&mut self, frames: usize) -> bool {
        // `ended` first: once it is set, every sample of the stream is visible in the ring.
        self.ended.load(Ordering::Acquire) || self.ring.len() >= frames * self.channels
    }

    /// The next frame as stereo; None when the ring is empty (the end, after `ready` said so).
    pub fn read(&mut self) -> Option<[f32; 2]> {
        let mut f = [0.0f32; 2];
        if !self.ring.pop_exact(&mut f[..self.channels]) {
            return None;
        }
        Some(if self.channels == 1 { [f[0], f[0]] } else { f })
    }
}

/// Decoding side of a streaming voice.
pub struct StreamFeed {
    decoder: Box<StreamDecoder>,
    ring: Producer<f32>,
    ended: Arc<AtomicBool>,
    channels: usize,
    looping: bool,
    /// Samples pushed since the last rewind (a loop that yields nothing ends instead of spinning).
    since_rewind: usize,
}

/// Splits an opened decoder into the voice's reader and the feed that decodes for it.
pub fn open(decoder: StreamDecoder, looping: bool) -> (StreamReader, StreamFeed) {
    let channels = decoder.channels.clamp(1, 2);
    let sample_rate = decoder.sample_rate;
    let ahead = (sample_rate as f32 * AHEAD_SECONDS) as usize;
    let (tx, rx) = ring(ahead.max(4096) * channels);
    let ended = Arc::new(AtomicBool::new(false));
    let reader = StreamReader { ring: rx, ended: ended.clone(), channels, sample_rate };
    let feed = StreamFeed { decoder: Box::new(decoder), ring: tx, ended, channels, looping, since_rewind: 0 };
    (reader, feed)
}

impl StreamFeed {
    /// Decodes into the ring until it is full or `limit` samples were pushed. False when the feed is done: the
    /// stream ended, or the voice was dropped.
    pub fn fill(&mut self, limit: usize) -> bool {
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
            for f in pending[..frames * src].chunks_exact(src) {
                let s = [f[0], if src > 1 { f[1] } else { f[0] }];
                self.ring.push_slice(&s[..dst]);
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

/// The feeds of the playing streams, topped up together.
#[derive(Default)]
pub struct Streamer {
    feeds: Vec<StreamFeed>,
}

impl Streamer {
    pub fn add(&mut self, feed: StreamFeed) {
        self.feeds.push(feed);
    }

    /// Fills every ring; drops the feeds that are done.
    pub fn pump(&mut self) {
        self.feeds.retain_mut(|f| f.fill(usize::MAX));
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
        loop {
            match rx.try_recv() {
                Ok(feed) => streamer.add(feed),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }
        streamer.pump();
        std::thread::park_timeout(WORKER_PERIOD);
    }
}
