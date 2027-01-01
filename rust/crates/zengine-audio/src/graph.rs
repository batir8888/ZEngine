//! The mixing graph (the C++ miniaudio node graph): voices -> their mixer group -> the group's effects -> the parent
//! group ... -> Master -> zone reverb -> master volume -> output. Everything is interleaved stereo at the output rate,
//! rendered in blocks.
//!
//! The graph is owned by the output callback ([`Renderer`]); nothing is shared with the main thread. The main thread
//! builds graphs and voices (all allocation and decoder setup happens there) and sends them, with parameter changes,
//! as [`Command`]s over a lock-free queue. What the callback replaces or removes goes back as [`Garbage`] to be freed
//! on the main thread. The callback therefore never locks, allocates, frees, reads files or decodes.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::decode::{INV_I16_SCALE, Pcm16};
use crate::dsp::{CHANNELS, Delay, Distortion, PassFilter, PeakEq, Reverb};
use crate::live::LiveReader;
use crate::mixer::{AudioEffect, AudioMixerAsset, AudioMixerGroup};
use crate::ring::{Consumer, Producer};
use crate::stream::StreamReader;

/// Frames rendered per block (group buffers are this long).
const BLOCK: usize = 256;

/// An effect's parameters, read from the asset on the main thread (the callback never sees the asset's maps).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EffectParams {
    Lowpass { cutoff: f32, order: f32 },
    Highpass { cutoff: f32, order: f32 },
    Echo { delay_ms: f32, decay: f32, wet: f32 },
    ParamEq { gain: f32, q: f32, frequency: f32 },
    Reverb { room_size: f32, damping: f32, wet: f32 },
    Distortion { drive: f32, mix: f32 },
}

fn param(params: &BTreeMap<String, f32>, key: &str, def: f32) -> f32 {
    params.get(key).copied().unwrap_or(def)
}

impl EffectParams {
    /// None for an unknown type.
    pub fn new(effect_type: &str, params: &BTreeMap<String, f32>) -> Option<Self> {
        let p = |k: &str, def: f32| param(params, k, def);
        Some(match effect_type {
            "Lowpass" => Self::Lowpass { cutoff: p("cutoff", 5000.0), order: p("order", 2.0) },
            "Highpass" => Self::Highpass { cutoff: p("cutoff", 200.0), order: p("order", 2.0) },
            "Echo" => Self::Echo {
                delay_ms: p("delay", 300.0),
                decay: p("decay", 0.5).clamp(0.0, 0.99),
                wet: p("wet", 0.5).clamp(0.0, 1.0),
            },
            "ParamEQ" => Self::ParamEq { gain: p("gain", 6.0), q: p("q", 1.0), frequency: p("frequency", 1000.0) },
            "Reverb" => Self::Reverb { room_size: p("roomSize", 0.6), damping: p("damping", 0.5), wet: p("wet", 0.35) },
            "Distortion" => Self::Distortion { drive: p("drive", 4.0), mix: p("mix", 1.0) },
            _ => return None,
        })
    }
}

pub enum Effect {
    Lowpass(PassFilter),
    Highpass(PassFilter),
    Echo(Delay),
    ParamEq(PeakEq),
    Reverb(Box<Reverb>),
    Distortion(Distortion),
}

impl Effect {
    /// The runtime node of an asset effect; None for an unknown type.
    pub fn new(fx: &AudioEffect, sample_rate: u32) -> Option<Self> {
        let sr = sample_rate as f32;
        Some(match EffectParams::new(&fx.effect_type, &fx.params)? {
            EffectParams::Lowpass { cutoff, order } => Effect::Lowpass(PassFilter::new(false, sr, cutoff, order)),
            EffectParams::Highpass { cutoff, order } => Effect::Highpass(PassFilter::new(true, sr, cutoff, order)),
            EffectParams::Echo { delay_ms, decay, wet } => {
                // The delay length is fixed when the graph is built (runtime changes only reach decay and wet).
                let mut d = Delay::new((delay_ms * 0.001 * sr).max(1.0) as usize, decay);
                d.wet = wet;
                Effect::Echo(d)
            }
            EffectParams::ParamEq { gain, q, frequency } => Effect::ParamEq(PeakEq::new(sr, gain, q, frequency)),
            EffectParams::Reverb { room_size, damping, wet } => {
                let mut r = Reverb::new(sample_rate);
                r.room_size = room_size;
                r.damping = damping;
                r.wet = wet;
                Effect::Reverb(Box::new(r))
            }
            EffectParams::Distortion { drive, mix } => Effect::Distortion(Distortion { drive, mix }),
        })
    }

    /// Applies new parameters (ignored when they are for another effect type). Never allocates.
    pub fn configure(&mut self, params: &EffectParams, sample_rate: u32) {
        let sr = sample_rate as f32;
        match (self, *params) {
            (Effect::Lowpass(f), EffectParams::Lowpass { cutoff, order })
            | (Effect::Highpass(f), EffectParams::Highpass { cutoff, order }) => f.configure(sr, cutoff, order),
            (Effect::Echo(d), EffectParams::Echo { decay, wet, .. }) => {
                d.decay = decay;
                d.wet = wet;
            }
            (Effect::ParamEq(e), EffectParams::ParamEq { gain, q, frequency }) => e.configure(sr, gain, q, frequency),
            (Effect::Reverb(r), EffectParams::Reverb { room_size, damping, wet }) => {
                r.room_size = room_size;
                r.damping = damping;
                r.wet = wet;
            }
            (Effect::Distortion(d), EffectParams::Distortion { drive, mix }) => {
                d.drive = drive;
                d.mix = mix;
            }
            _ => {}
        }
    }

    fn tail_blocks(&self, sample_rate: u32) -> u32 {
        match self {
            Effect::Distortion(_) => 0,
            Effect::Lowpass(_) | Effect::Highpass(_) | Effect::ParamEq(_) => (sample_rate / (BLOCK as u32 * 8)).max(16),
            Effect::Echo(d) => {
                let delay_blocks = d.frames().div_ceil(BLOCK) as u32 + 2;
                if d.decay <= 1e-4 {
                    delay_blocks
                } else {
                    let repeats = (-9.21034 / d.decay.min(0.995).ln()).ceil().clamp(1.0, 48.0) as u32;
                    delay_blocks.saturating_mul(repeats)
                }
            }
            Effect::Reverb(r) => {
                if r.wet <= 1e-6 {
                    0
                } else {
                    ((4.0 + r.room_size.clamp(0.0, 1.0) * 4.0) * sample_rate as f32 / BLOCK as f32) as u32
                }
            }
        }
    }

    fn process(&mut self, buf: &mut [f32]) {
        match self {
            Effect::Lowpass(f) | Effect::Highpass(f) => f.process(buf),
            Effect::Echo(d) => d.process(buf),
            Effect::ParamEq(e) => e.process(buf),
            Effect::Reverb(r) => r.process(buf),
            Effect::Distortion(d) => d.process(buf),
        }
    }
}

pub struct Group {
    pub name: String,
    /// Index of the parent group (always smaller); None for Master.
    parent: Option<usize>,
    /// The mixer's volume (dB); `gain` combines it with the runtime multiplier.
    pub volume_db: f32,
    pub gain: f32,
    /// The non-bypassed effects of the asset group, in order.
    pub effects: Vec<Effect>,
    buf: Vec<f32>,
    /// True when any audible voice or child group mixed into `buf` on the current block.
    active: bool,
    /// True when `buf` holds non-zero samples from the previous block and must be cleared before mixing.
    buf_dirty: bool,
    /// Remaining silent blocks to keep stateful effects (Echo/Reverb/IIR) awake after input stops.
    tail_blocks: u32,
    /// Maximum tail duration in blocks across `effects`.
    max_tail_blocks: u32,
}

// ---------------------------------------------------------------- voices

/// What a voice plays.
pub enum Source {
    /// Decompress on load: shared compact 16-bit PCM.
    Pcm { pcm: Arc<Pcm16>, pos: usize },
    /// Compressed in memory or streamed: decoded ahead by a [`crate::stream::StreamFeed`].
    Stream(Box<StreamReader>),
    /// Real-time pushed PCM stream (voice chat / procedural audio).
    Live(Box<LiveReader>),
}

impl Source {
    pub fn sample_rate(&self) -> u32 {
        match self {
            Source::Pcm { pcm, .. } => pcm.sample_rate,
            Source::Stream(r) => r.sample_rate,
            Source::Live(r) => r.sample_rate,
        }
    }

    /// `frames` frames can be read without waiting for the decoder (or the end comes first).
    fn ready(&mut self, frames: usize) -> bool {
        match self {
            Source::Pcm { .. } | Source::Live(_) => true,
            Source::Stream(r) => r.ready(frames),
        }
    }

    /// The next frame as stereo (mono is copied to both channels).
    #[inline]
    fn read(&mut self) -> Option<[f32; 2]> {
        match self {
            Source::Pcm { pcm, pos } => {
                let c = pcm.channels;
                let f = pcm.samples.get(*pos..*pos + c)?;
                *pos += c;
                let s0 = f[0] as f32 * INV_I16_SCALE;
                Some(if c == 1 { [s0, s0] } else { [s0, f[1] as f32 * INV_I16_SCALE] })
            }
            Source::Stream(r) => r.read(),
            Source::Live(r) => r.read(),
        }
    }

    /// Back to the start; streams loop on the decoding side and never rewind here.
    fn rewind(&mut self) -> bool {
        match self {
            Source::Pcm { pos, .. } => {
                *pos = 0;
                true
            }
            Source::Stream(_) | Source::Live(_) => false,
        }
    }
    /// Current position in source frames (0 for streams before reads).
    fn frame_pos(&self) -> u64 {
        match self {
            Source::Pcm { pcm, pos } => (*pos / pcm.channels.max(1)) as u64,
            Source::Stream(_) | Source::Live(_) => 0,
        }
    }

    /// Seeks PCM source to `frame` (returns true on PCM; streams are not seeked on the callback thread).
    fn seek_frame(&mut self, frame: usize) -> bool {
        match self {
            Source::Pcm { pcm, pos } => {
                *pos = frame.saturating_mul(pcm.channels).min(pcm.samples.len());
                true
            }
            Source::Stream(_) | Source::Live(_) => false,
        }
    }
}

/// The per-frame parameters of a voice, set by the main thread.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VoiceParams {
    pub volume: f32,
    pub pitch: f32,
    /// Doppler pitch factor (3D sounds).
    pub doppler: f32,
    /// Per-channel gains of 3D sounds (attenuation and panning); 1 for 2D sounds.
    pub pan: [f32; 2],
    /// When true, playback stays silent without advancing or finishing.
    pub paused: bool,
}

impl Default for VoiceParams {
    fn default() -> Self {
        Self { volume: 1.0, pitch: 1.0, doppler: 1.0, pan: [1.0, 1.0], paused: false }
    }
}

/// A playing sound. Built on the main thread, then owned by the callback, which advances the playback.
pub struct Voice {
    source: Source,
    pub group: usize,
    pub params: VoiceParams,
    pub looping: bool,
    /// Cleared by the callback once a non-looping sound reached its end (read by the main thread).
    playing: Arc<AtomicBool>,
    /// Current playback position in source frames (updated on the callback thread, read lock-free on main thread).
    position_frames: Arc<AtomicU64>,
    stream_frames: u64,
    /// Source rate / output rate.
    rate_ratio: f64,
    /// Linear interpolation between frames `a` and `b` (`frac` in 0..1); `b_end` marks the padding after the end.
    frac: f64,
    a: [f32; 2],
    b: [f32; 2],
    b_end: bool,
    primed: bool,
    /// Gains applied during the last block (ramped to the new ones over the next block).
    last_gain: Option<[f32; 2]>,
}

impl Voice {
    pub fn new(source: Source, group: usize, output_rate: u32, playing: Arc<AtomicBool>) -> Self {
        Self::with_position(source, group, output_rate, playing, Arc::new(AtomicU64::new(0)))
    }

    pub fn with_position(
        source: Source,
        group: usize,
        output_rate: u32,
        playing: Arc<AtomicBool>,
        position_frames: Arc<AtomicU64>,
    ) -> Self {
        let rate_ratio = source.sample_rate() as f64 / output_rate.max(1) as f64;
        playing.store(true, Ordering::Relaxed);
        position_frames.store(source.frame_pos(), Ordering::Relaxed);
        Self {
            source,
            group,
            params: VoiceParams::default(),
            looping: false,
            playing,
            position_frames,
            stream_frames: 0,
            rate_ratio,
            frac: 0.0,
            a: [0.0; 2],
            b: [0.0; 2],
            b_end: false,
            primed: false,
            last_gain: None,
        }
    }

    fn seek(&mut self, frame: usize) {
        if self.source.seek_frame(frame) {
            self.primed = false;
            self.frac = 0.0;
            self.b_end = false;
            self.position_frames.store(self.source.frame_pos(), Ordering::Relaxed);
        }
    }

    fn playing(&self) -> bool {
        self.playing.load(Ordering::Relaxed)
    }

    fn finish(&self) {
        self.playing.store(false, Ordering::Relaxed);
    }

    fn fetch(&mut self) -> Option<[f32; 2]> {
        if let Some(f) = self.source.read() {
            self.stream_frames = self.stream_frames.wrapping_add(1);
            return Some(f);
        }
        if self.looping && self.source.rewind() {
            self.stream_frames = 0;
            return self.source.read();
        }
        None
    }

    /// The next output frame; false in the second value once the sound ended.
    fn next_frame(&mut self, step: f64) -> ([f32; 2], bool) {
        if !self.primed {
            self.primed = true;
            match self.fetch() {
                Some(f) => self.a = f,
                None => return ([0.0; 2], false),
            }
            match self.fetch() {
                Some(f) => self.b = f,
                None => self.b_end = true,
            }
        }
        let t = self.frac as f32;
        let out = [self.a[0] + (self.b[0] - self.a[0]) * t, self.a[1] + (self.b[1] - self.a[1]) * t];
        self.frac += step;
        while self.frac >= 1.0 {
            self.frac -= 1.0;
            if self.b_end {
                return (out, false);
            }
            self.a = self.b;
            match self.fetch() {
                Some(f) => self.b = f,
                None => {
                    self.b = [0.0; 2];
                    self.b_end = true;
                }
            }
        }
        (out, true)
    }

    /// Advances a muted/virtualized voice by `frames` output frames without resampling or mixing.
    fn advance_silent(&mut self, frames: usize, step: f64) {
        if step <= 0.0 {
            return;
        }
        let advance = self.frac + frames as f64 * step;
        let whole = advance.floor() as usize;
        self.frac = advance - whole as f64;
        if whole == 0 {
            return;
        }
        match &mut self.source {
            Source::Pcm { pcm, pos } => {
                let ch = pcm.channels.max(1);
                let total = pcm.frames();
                if total == 0 {
                    self.finish();
                    return;
                }
                let mut cur = *pos / ch;
                if self.primed {
                    let back = if self.b_end { 1 } else { 2 };
                    cur = if self.looping { (cur + total - (back % total)) % total } else { cur.saturating_sub(back) };
                    self.primed = false;
                    self.b_end = false;
                }
                let next = cur.saturating_add(whole);
                if next >= total {
                    if self.looping {
                        *pos = (next % total) * ch;
                    } else {
                        *pos = total * ch;
                        self.finish();
                    }
                } else {
                    *pos = next * ch;
                }
            }
            Source::Stream(r) => {
                if !r.ready(whole + 2) {
                    return;
                }
                if self.primed {
                    if whole == 1 && !self.b_end {
                        self.a = self.b;
                        match r.read() {
                            Some(f) => {
                                self.b = f;
                                self.stream_frames = self.stream_frames.wrapping_add(1);
                            }
                            None => {
                                self.b = [0.0; 2];
                                self.b_end = true;
                            }
                        }
                        return;
                    }
                    let back = if self.b_end { 1 } else { 2 };
                    if whole >= back {
                        let need = whole - back;
                        let skipped = r.skip(need);
                        self.stream_frames = self.stream_frames.wrapping_add(skipped as u64);
                        self.primed = false;
                        self.b_end = false;
                        if skipped < need {
                            self.finish();
                        }
                    } else if self.b_end {
                        self.finish();
                    }
                } else {
                    let skipped = r.skip(whole);
                    self.stream_frames = self.stream_frames.wrapping_add(skipped as u64);
                    if skipped < whole {
                        self.finish();
                    }
                }
            }
            Source::Live(r) => {
                self.primed = false;
                self.b_end = false;
                self.stream_frames = self.stream_frames.wrapping_add(whole as u64);
                if r.skip(whole) {
                    self.finish();
                }
            }
        }
    }

    /// Unity-rate (`step == 1.0`, `frac == 0.0`) fast mixing path for PCM and streaming voices.
    fn mix_unity(&mut self, out: &mut [f32], start: [f32; 2], target: [f32; 2]) -> bool {
        let frames = out.len() / CHANNELS;
        if frames == 0 {
            return false;
        }
        let constant_gain = (target[0] - start[0]).abs() <= 1e-6 && (target[1] - start[1]).abs() <= 1e-6;
        let inv_frames = 1.0 / frames as f32;
        let dg = [(target[0] - start[0]) * inv_frames, (target[1] - start[1]) * inv_frames];
        let mut g = start;

        match &mut self.source {
            Source::Pcm { pcm, pos } => {
                let ch = pcm.channels.max(1);
                let total = pcm.frames();
                if total == 0 {
                    self.finish();
                    return false;
                }
                if self.primed {
                    let cur = *pos / ch;
                    let back = if self.b_end { 1 } else { 2 };
                    let restored =
                        if self.looping { (cur + total - (back % total)) % total } else { cur.saturating_sub(back) };
                    *pos = restored * ch;
                    self.primed = false;
                    self.b_end = false;
                }
                let samples = &pcm.samples;
                let out_frames = out.as_chunks_mut::<CHANNELS>().0;
                let mut written = 0usize;
                let mut mixed_any = false;
                while written < frames {
                    let cur_frame = *pos / ch;
                    if cur_frame >= total {
                        if self.looping {
                            *pos = 0;
                            continue;
                        }
                        self.finish();
                        break;
                    }
                    let take = (frames - written).min(total - cur_frame);
                    let dst = &mut out_frames[written..written + take];
                    let src_start = *pos;
                    if ch == 1 {
                        let src = &samples[src_start..src_start + take];
                        if constant_gain {
                            let s0 = start[0] * INV_I16_SCALE;
                            let s1 = start[1] * INV_I16_SCALE;
                            for (o, &v) in dst.iter_mut().zip(src) {
                                let vf = v as f32;
                                o[0] += vf * s0;
                                o[1] += vf * s1;
                            }
                        } else {
                            for (o, &v) in dst.iter_mut().zip(src) {
                                g[0] += dg[0];
                                g[1] += dg[1];
                                let vf = v as f32 * INV_I16_SCALE;
                                o[0] += vf * g[0];
                                o[1] += vf * g[1];
                            }
                        }
                    } else {
                        let src = &samples[src_start..src_start + take * ch];
                        if ch == 2 && constant_gain {
                            let s0 = start[0] * INV_I16_SCALE;
                            let s1 = start[1] * INV_I16_SCALE;
                            for (o, f) in dst.iter_mut().zip(src.as_chunks::<2>().0) {
                                o[0] += f[0] as f32 * s0;
                                o[1] += f[1] as f32 * s1;
                            }
                        } else if ch == 2 {
                            for (o, f) in dst.iter_mut().zip(src.as_chunks::<2>().0) {
                                g[0] += dg[0];
                                g[1] += dg[1];
                                o[0] += f[0] as f32 * (INV_I16_SCALE * g[0]);
                                o[1] += f[1] as f32 * (INV_I16_SCALE * g[1]);
                            }
                        } else {
                            for (o, f) in dst.iter_mut().zip(src.chunks_exact(ch)) {
                                if !constant_gain {
                                    g[0] += dg[0];
                                    g[1] += dg[1];
                                }
                                o[0] += f[0] as f32 * (INV_I16_SCALE * g[0]);
                                o[1] += f[1] as f32 * (INV_I16_SCALE * g[1]);
                            }
                        }
                    }
                    *pos += take * ch;
                    written += take;
                    mixed_any = true;
                }
                mixed_any
            }
            Source::Stream(r) => {
                if self.primed {
                    // Drain the 1..2 primed frames first before switching to bulk reads.
                    let out_frames = out.as_chunks_mut::<CHANNELS>().0;
                    let mut written = 0usize;
                    if written < frames {
                        if !constant_gain {
                            g[0] += dg[0];
                            g[1] += dg[1];
                        }
                        out_frames[0][0] += self.a[0] * g[0];
                        out_frames[0][1] += self.a[1] * g[1];
                        written += 1;
                    }
                    if self.b_end {
                        self.primed = false;
                        self.b_end = false;
                        self.finish();
                        return true;
                    }
                    if written < frames {
                        if !constant_gain {
                            g[0] += dg[0];
                            g[1] += dg[1];
                        }
                        out_frames[1][0] += self.b[0] * g[0];
                        out_frames[1][1] += self.b[1] * g[1];
                        written += 1;
                    }
                    self.primed = false;
                    self.b_end = false;
                    let mut tmp = [[0.0f32; 2]; BLOCK];
                    let rem = frames - written;
                    if rem > 0 {
                        let got = r.read_block(&mut tmp[..rem]);
                        self.stream_frames = self.stream_frames.wrapping_add(got as u64);
                        let dst = &mut out_frames[written..written + got];
                        if constant_gain {
                            for (o, s) in dst.iter_mut().zip(&tmp[..got]) {
                                o[0] += s[0] * start[0];
                                o[1] += s[1] * start[1];
                            }
                        } else {
                            for (o, s) in dst.iter_mut().zip(&tmp[..got]) {
                                g[0] += dg[0];
                                g[1] += dg[1];
                                o[0] += s[0] * g[0];
                                o[1] += s[1] * g[1];
                            }
                        }
                        if got < rem {
                            self.finish();
                        }
                    }
                    return true;
                }
                let mut tmp = [[0.0f32; 2]; BLOCK];
                let got = r.read_block(&mut tmp[..frames]);
                self.stream_frames = self.stream_frames.wrapping_add(got as u64);
                let out_frames = out.as_chunks_mut::<CHANNELS>().0;
                if constant_gain {
                    for (o, s) in out_frames[..got].iter_mut().zip(&tmp[..got]) {
                        o[0] += s[0] * start[0];
                        o[1] += s[1] * start[1];
                    }
                } else {
                    for (o, s) in out_frames[..got].iter_mut().zip(&tmp[..got]) {
                        g[0] += dg[0];
                        g[1] += dg[1];
                        o[0] += s[0] * g[0];
                        o[1] += s[1] * g[1];
                    }
                }
                if got < frames {
                    self.finish();
                }
                got > 0
            }
            Source::Live(r) => {
                self.primed = false;
                self.b_end = false;
                let mut tmp = [[0.0f32; 2]; BLOCK];
                let (got, ended) = r.read_block(&mut tmp[..frames]);
                self.stream_frames = self.stream_frames.wrapping_add(got as u64);
                let out_frames = out.as_chunks_mut::<CHANNELS>().0;
                if constant_gain {
                    for (o, s) in out_frames[..got].iter_mut().zip(&tmp[..got]) {
                        o[0] += s[0] * start[0];
                        o[1] += s[1] * start[1];
                    }
                } else {
                    for (o, s) in out_frames[..got].iter_mut().zip(&tmp[..got]) {
                        g[0] += dg[0];
                        g[1] += dg[1];
                        o[0] += s[0] * g[0];
                        o[1] += s[1] * g[1];
                    }
                }
                if ended {
                    self.finish();
                }
                got > 0
            }
        }
    }

    /// Mixes one block into `out` (stereo, `out.len() / 2` frames); returns true if audible audio was mixed.
    fn mix(&mut self, out: &mut [f32]) -> bool {
        let frames = out.len() / CHANNELS;
        let p = self.params;
        let target = [p.volume * p.pan[0], p.volume * p.pan[1]];
        let step = self.rate_ratio * (p.pitch.max(0.0) * p.doppler.max(0.0)) as f64;
        let start = self.last_gain.unwrap_or(target);
        self.last_gain = Some(target);

        // Skip resampling and mixing completely for silent/virtualized voices while keeping playback position exact.
        if start[0] <= 1e-6 && start[1] <= 1e-6 && target[0] <= 1e-6 && target[1] <= 1e-6 {
            self.advance_silent(frames, step);
            let pos = match &self.source {
                Source::Pcm { .. } => self.source.frame_pos(),
                Source::Stream(_) | Source::Live(_) => self.stream_frames,
            };
            self.position_frames.store(pos, Ordering::Relaxed);
            return false;
        }

        // A stream the decoder has not caught up with stays silent for this block (and resumes where it was).
        if !self.source.ready((frames as f64 * step).ceil() as usize + 2) {
            return false;
        }

        let mixed = if (step - 1.0).abs() < 1e-6 && self.frac.abs() < 1e-6 && frames <= BLOCK {
            self.mix_unity(out, start, target)
        } else {
            let inv_frames = 1.0 / frames.max(1) as f32;
            let dg = [(target[0] - start[0]) * inv_frames, (target[1] - start[1]) * inv_frames];
            let mut g = start;
            let mut any = false;
            for frame in out.as_chunks_mut::<CHANNELS>().0.iter_mut() {
                g[0] += dg[0];
                g[1] += dg[1];
                let (s, more) = self.next_frame(step);
                frame[0] += s[0] * g[0];
                frame[1] += s[1] * g[1];
                any = true;
                if !more {
                    self.finish();
                    break;
                }
            }
            any
        };
        let pos = match &self.source {
            Source::Pcm { .. } => self.source.frame_pos(),
            Source::Stream(_) | Source::Live(_) => self.stream_frames,
        };
        self.position_frames.store(pos, Ordering::Relaxed);
        mixed
    }
}

// ---------------------------------------------------------------- graph

pub struct Graph {
    pub sample_rate: u32,
    /// Master volume (0 when muted).
    pub volume: f32,
    /// Parents before children; [0] is Master.
    pub groups: Vec<Group>,
    /// Master -> zone reverb -> output (dry 1, wet set from the reverb zones around the listener).
    pub zone_reverb: Reverb,
    zone_tail_blocks: u32,
    zone_max_tail_blocks: u32,
    /// Voice slots (the main thread picks the slot of each voice).
    pub voices: Vec<Option<Box<Voice>>>,
    master: Vec<f32>,
}

/// `n` empty voice slots.
pub fn voice_slots(n: usize) -> Vec<Option<Box<Voice>>> {
    std::iter::repeat_with(|| None).take(n).collect()
}

impl Graph {
    /// The graph of `mixer` with `slots` voice slots.
    pub fn new(sample_rate: u32, mixer: &AudioMixerAsset, slots: usize) -> Self {
        let mut g = Self {
            sample_rate,
            volume: 1.0,
            groups: Vec::new(),
            zone_reverb: Reverb::new(sample_rate),
            zone_tail_blocks: 0,
            zone_max_tail_blocks: 0,
            voices: voice_slots(slots),
            master: vec![0.0; BLOCK * CHANNELS],
        };
        g.build(mixer);
        g
    }

    pub fn find_group(&self, name: &str) -> Option<usize> {
        self.groups.iter().position(|g| g.name == name)
    }

    /// Master (implicit when the mixer has none) and every group, parents first; each group's non-bypassed effects
    /// in order. Group volumes start at 0 dB (the mixer values are applied afterwards).
    fn build(&mut self, mixer: &AudioMixerAsset) {
        self.groups.clear();
        self.zone_reverb.wet = 0.0;
        let mut list: Vec<AudioMixerGroup> = mixer.groups.clone();
        if mixer.find("Master").is_none() {
            list.insert(0, AudioMixerGroup::new("Master", ""));
        }
        // Parents first (16 passes: deeper chains and cycles are left out, as in C++).
        let mut ordered: Vec<(AudioMixerGroup, String)> = Vec::new();
        for _ in 0..16 {
            if ordered.len() >= list.len() {
                break;
            }
            for g in &list {
                if ordered.iter().any(|(o, _)| o.name == g.name) {
                    continue;
                }
                let parent = if g.name == "Master" {
                    String::new()
                } else if g.parent.is_empty() {
                    "Master".to_owned()
                } else {
                    g.parent.clone()
                };
                if !parent.is_empty() && !ordered.iter().any(|(o, _)| o.name == parent) {
                    continue;
                }
                ordered.push((g.clone(), parent));
            }
        }
        // Master is the only root and comes first (every other group waits for its parent).
        for (g, parent) in ordered {
            let parent = if parent.is_empty() { None } else { self.find_group(&parent) };
            let effects: Vec<Effect> =
                g.effects.iter().filter(|fx| !fx.bypass).filter_map(|fx| Effect::new(fx, self.sample_rate)).collect();
            let max_tail_blocks = effects.iter().map(|e| e.tail_blocks(self.sample_rate)).max().unwrap_or(0);
            self.groups.push(Group {
                name: g.name.clone(),
                parent,
                volume_db: g.volume_db,
                gain: 1.0,
                effects,
                buf: vec![0.0; BLOCK * CHANNELS],
                active: false,
                buf_dirty: false,
                tail_blocks: 0,
                max_tail_blocks,
            });
        }
    }

    /// Renders `out.len() / 2` interleaved stereo frames.
    pub fn render(&mut self, out: &mut [f32]) {
        for chunk in out.chunks_mut(BLOCK * CHANNELS) {
            let n = chunk.len();
            for g in &mut self.groups {
                if g.buf_dirty {
                    g.buf[..n].fill(0.0);
                    g.buf_dirty = false;
                }
                g.active = false;
            }
            for v in self.voices.iter_mut().flatten() {
                if v.playing()
                    && !v.params.paused
                    && let Some(g) = self.groups.get_mut(v.group)
                    && v.mix(&mut g.buf[..n])
                {
                    g.active = true;
                    g.buf_dirty = true;
                }
            }
            // Children before parents: bypass silent groups with no pending effect tail.
            let mut master_active = false;
            self.master[..n].fill(0.0);
            for i in (0..self.groups.len()).rev() {
                let (head, tail) = self.groups.split_at_mut(i);
                let g = &mut tail[0];
                let has_input = g.active;
                if has_input {
                    g.tail_blocks = g.max_tail_blocks;
                } else if g.tail_blocks > 0 {
                    g.tail_blocks -= 1;
                } else {
                    continue;
                }
                let buf = &mut g.buf[..n];
                if has_input && g.gain != 1.0 {
                    let gain = g.gain;
                    buf.iter_mut().for_each(|x| *x *= gain);
                }
                if !g.effects.is_empty() {
                    g.buf_dirty = true;
                    for e in &mut g.effects {
                        e.process(buf);
                    }
                }
                match g.parent {
                    Some(p) => {
                        let parent = &mut head[p];
                        parent.buf[..n].iter_mut().zip(buf.iter()).for_each(|(d, s)| *d += s);
                        parent.active = true;
                        parent.buf_dirty = true;
                    }
                    None => {
                        self.master[..n].iter_mut().zip(buf.iter()).for_each(|(d, s)| *d += s);
                        master_active = true;
                    }
                }
            }
            if master_active {
                self.zone_tail_blocks = self.zone_max_tail_blocks;
            } else if self.zone_tail_blocks > 0 {
                self.zone_tail_blocks -= 1;
            }
            if !master_active && self.zone_tail_blocks == 0 {
                chunk.fill(0.0);
                continue;
            }
            if self.zone_reverb.wet > 1e-6 {
                self.zone_reverb.process(&mut self.master[..n]);
            }
            let vol = self.volume;
            for (o, m) in chunk.iter_mut().zip(&self.master[..n]) {
                *o = m * vol;
            }
        }
    }
}

// ---------------------------------------------------------------- commands

/// Main thread -> callback. Applying one never allocates or frees; whatever it replaces goes back as [`Garbage`].
pub enum Command {
    /// A new graph (mixer rebuild): its voices start empty.
    Graph(Box<Graph>),
    /// A larger voice table; the playing voices move over to the same slots.
    Slots(Vec<Option<Box<Voice>>>),
    Play(usize, Box<Voice>),
    Stop(usize),
    Voice(usize, VoiceParams),
    Seek(usize, usize),
    Volume(f32),
    GroupGain(usize, f32),
    Effect {
        group: usize,
        index: usize,
        params: EffectParams,
    },
    Zone {
        wet: f32,
        room_size: f32,
        damping: f32,
    },
}

/// Callback -> main thread: replaced or removed objects, freed there.
pub enum Garbage {
    Graph(#[allow(dead_code)] Box<Graph>),
    Slots(#[allow(dead_code)] Vec<Option<Box<Voice>>>),
    Voice(#[allow(dead_code)] Box<Voice>),
}

/// The output callback's side: owns the graph, applies the queued commands, renders.
pub struct Renderer {
    graph: Box<Graph>,
    commands: Consumer<Command>,
    garbage: Producer<Garbage>,
}

impl Renderer {
    pub fn new(graph: Box<Graph>, commands: Consumer<Command>, garbage: Producer<Garbage>) -> Self {
        Self { graph, commands, garbage }
    }

    /// Applies the queued commands, then renders `out.len() / 2` interleaved stereo frames. Real-time safe.
    pub fn process(&mut self, out: &mut [f32]) {
        #[cfg(test)]
        let _guard = crate::rt_check::forbid();
        // Each command returns at most one object: stop (until the next buffer) while the garbage queue is full.
        while self.garbage.free() > 0 {
            let Some(c) = self.commands.pop() else { break };
            self.apply(c);
        }
        self.graph.render(out);
    }

    fn discard(&mut self, g: Garbage) {
        // Cannot fail (one free slot was checked per command); leaking beats freeing here.
        if let Err(g) = self.garbage.push(g) {
            std::mem::forget(g);
        }
    }

    fn apply(&mut self, c: Command) {
        let g = &mut *self.graph;
        match c {
            Command::Graph(new) => {
                let old = std::mem::replace(&mut self.graph, new);
                self.discard(Garbage::Graph(old));
            }
            Command::Slots(mut slots) => {
                for (dst, src) in slots.iter_mut().zip(g.voices.iter_mut()) {
                    *dst = src.take();
                }
                std::mem::swap(&mut slots, &mut g.voices);
                self.discard(Garbage::Slots(slots));
            }
            Command::Play(slot, v) => match g.voices.get_mut(slot) {
                Some(s) => {
                    if let Some(old) = s.replace(v) {
                        self.discard(Garbage::Voice(old));
                    }
                }
                None => self.discard(Garbage::Voice(v)),
            },
            Command::Stop(slot) => {
                if let Some(v) = g.voices.get_mut(slot).and_then(Option::take) {
                    self.discard(Garbage::Voice(v));
                }
            }
            Command::Voice(slot, params) => {
                if let Some(Some(v)) = g.voices.get_mut(slot) {
                    v.params = params;
                }
            }
            Command::Seek(slot, frame) => {
                if let Some(Some(v)) = g.voices.get_mut(slot) {
                    v.seek(frame);
                }
            }
            Command::Volume(v) => g.volume = v,
            Command::GroupGain(i, gain) => {
                if let Some(grp) = g.groups.get_mut(i) {
                    grp.gain = gain;
                }
            }
            Command::Effect { group, index, params } => {
                let sr = g.sample_rate;
                if let Some(grp) = g.groups.get_mut(group)
                    && let Some(e) = grp.effects.get_mut(index)
                {
                    e.configure(&params, sr);
                    grp.max_tail_blocks = grp.effects.iter().map(|fx| fx.tail_blocks(sr)).max().unwrap_or(0);
                }
            }
            Command::Zone { wet, room_size, damping } => {
                let sr = g.sample_rate;
                let r = &mut g.zone_reverb;
                r.wet = wet;
                r.room_size = room_size;
                r.damping = damping;
                g.zone_max_tail_blocks = if wet <= 1e-6 {
                    0
                } else {
                    ((4.0 + room_size.clamp(0.0, 1.0) * 4.0) * sr as f32 / BLOCK as f32) as u32
                };
            }
        }
    }
}
