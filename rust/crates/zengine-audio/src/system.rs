//! The audio runtime: 2D/3D sources, mixer groups with effects and snapshots, reverb zones, rolloff curves,
//! Doppler and voice priorities (FR-AUD-01, FR-AUD-02). Port of `AudioSystem` (Audio.cpp).
//!
//! The C++ engine ran a miniaudio node graph on the device thread. Here the [`Graph`] is owned by the cpal output
//! callback ([`Renderer`]); this side owns the bookkeeping (clip caches, listener, voice priorities, snapshot
//! transitions) and sends voices, graphs and parameter changes to it over a lock-free queue (see `graph.rs`). 3D
//! attenuation, panning and Doppler are computed here from the listener and source positions (miniaudio's
//! spatializer rules) and handed to the graph as per-channel gains and a pitch factor. Streaming clips are decoded
//! ahead by a worker thread (see `stream.rs`). Headless mode has no device: [`AudioSystem::read_frames`] runs the
//! callback side on the caller's thread (tests).

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Instant;

#[cfg(not(target_os = "emscripten"))]
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
#[cfg(not(target_os = "emscripten"))]
use cpal::{FromSample, SampleFormat, SizedSample};
use zengine_assets::AssetDatabase;
use zengine_core::{JobSystem, Json, ObjectId, files, log_warn};
use zengine_math::Vec3;
use zengine_scene::Scene;
use zengine_scene::components::{AudioListener, AudioReverbZone, AudioSource, Camera};

use crate::assets::audio_import_settings;
use crate::capture::AudioCapture;
use crate::decode::{Origin, Pcm16, StreamDecoder, decode_file};
use crate::graph::{Command, EffectParams, Garbage, Graph, Renderer, Source, Voice, VoiceParams, voice_slots};
use crate::live::{self, LiveWriter};
use crate::mixer::{AudioConfig, AudioImportSettings, AudioMixerAsset, LoadType, atoi, db_to_linear};
use crate::ring::{Consumer, Producer, ring};
use crate::stream::{self, PREFILL_SECONDS, StreamFeed, StreamHost, Streamer};
#[cfg(target_os = "emscripten")]
use crate::web::{Stream as OutputStream, open_device, start_stream};

#[cfg(not(target_os = "emscripten"))]
type OutputStream = cpal::Stream;

/// Default RAM budget for decoded 16-bit PCM cache (128 MiB).
pub const DEFAULT_PCM_CACHE_BUDGET: usize = 128 * 1024 * 1024;
/// Default RAM budget for compressed-in-memory file bytes cache (64 MiB).
pub const DEFAULT_FILE_CACHE_BUDGET: usize = 64 * 1024 * 1024;

/// Output rate of the headless graph (and its channel count is always 2).
const HEADLESS_RATE: u32 = 48000;
/// miniaudio's speed of sound for Doppler.
#[cfg(test)]
const SPEED_OF_SOUND: f32 = 343.3;
/// Panning floor: a channel facing away from the sound keeps at least this gain (miniaudio's default).
#[cfg(test)]
const MIN_CHANNEL_GAIN: f32 = 0.2;
/// Voice slots of a new graph (doubled when they run out).
const INITIAL_SLOTS: usize = 64;
/// Commands (and returned objects) in flight between the main thread and the callback; more wait on this side.
const QUEUE_SIZE: usize = 1024;
/// Frames the callback renders at a time when the device does not fix its buffer size (larger buffers are split).
#[cfg(not(target_os = "emscripten"))]
const CALLBACK_FRAMES: usize = 4096;
/// Frames rendered per streaming refill in headless mode.
const HEADLESS_CHUNK: usize = 1024;
/// Zone reverb of a new graph: wet, room size, damping (the reverb's defaults, silent).
const DEFAULT_ZONE: [f32; 3] = [0.0, 0.6, 0.5];

/// Main-thread end of the running engine.
struct Output {
    /// The device stream (None when headless). Dropped first: it stops the callback, which owns the graph.
    _stream: Option<OutputStream>,
    /// Headless: the callback side, run by `read_frames`.
    renderer: Option<Renderer>,
    sample_rate: u32,
    commands: Producer<Command>,
    garbage: Consumer<Garbage>,
    /// Commands waiting for room in the queue (sent, in order, before any newer one).
    pending: VecDeque<Command>,
    streams: StreamHost,
    /// Size of the graph's voice table and its free slots.
    slots: usize,
    free_slots: Vec<usize>,
    /// Name and mixer volume (dB) of the graph's groups, in graph order.
    groups: Vec<(String, f32)>,
    /// Zone reverb last sent: wet, room size, damping.
    zone: [f32; 3],
}

impl Output {
    fn find_group(&self, name: &str) -> Option<usize> {
        self.groups.iter().position(|(n, _)| n == name)
    }

    /// Frees what the callback handed back and queues the waiting commands.
    fn flush(&mut self) {
        while self.garbage.pop().is_some() {}
        while let Some(c) = self.pending.pop_front() {
            if let Err(c) = self.commands.push(c) {
                self.pending.push_front(c);
                break;
            }
        }
    }

    /// Sends a command (it waits on this side while the queue is full).
    fn send(&mut self, c: Command) {
        self.flush();
        if !self.pending.is_empty() {
            self.pending.push_back(c);
        } else if let Err(c) = self.commands.push(c) {
            self.pending.push_back(c);
        }
    }

    /// Sends a value that is sent again until it arrives: false (dropped) when the queue is backed up.
    fn try_send(&mut self, c: Command) -> bool {
        self.pending.is_empty() && self.commands.push(c).is_ok()
    }

    /// A free voice slot; the table doubles when it is full.
    fn alloc_slot(&mut self) -> usize {
        if let Some(s) = self.free_slots.pop() {
            return s;
        }
        let n = self.slots * 2;
        self.send(Command::Slots(voice_slots(n)));
        self.free_slots.extend((self.slots + 1..n).rev());
        let s = self.slots;
        self.slots = n;
        s
    }
}

/// Main-thread state of a playing voice.
struct VoiceState {
    slot: usize,
    /// Cleared by the callback when a non-looping sound ends.
    playing: Arc<AtomicBool>,
    /// Current playback frame reported by the callback thread.
    position_frames: Arc<AtomicU64>,
    source_sample_rate: u32,
    paused: bool,
    /// Current parameters (volume 0 while virtual) and the last ones the callback received.
    params: VoiceParams,
    sent: Option<VoiceParams>,
    /// Volume with the custom rolloff (what plays while the voice is real).
    gain: f32,
    last_pos: Option<Vec3>,
    virtualized: bool,
    audibility: f32,
    /// Parsed `custom_rolloff` keypoints cached per `(scene.uid(), family_version("AudioSource"))`.
    rolloff_stamp: (u64, u64),
    rolloff_keys: Vec<(f32, f32)>,
}

/// Main-thread state of an overlapping one-shot voice (`PlayOneShot` / `PlayClipAtPoint`).
struct OneShotState {
    slot: usize,
    playing: Arc<AtomicBool>,
    owner_comp: Option<ObjectId>,
    fixed_pos: Option<Vec3>,
    volume_scale: f32,
    ignore_listener_pause: bool,
    spatial_blend: f32,
    min_distance: f32,
    max_distance: f32,
    rolloff_mode: i32,
    params: VoiceParams,
    sent: Option<VoiceParams>,
    rolloff_stamp: (u64, u64),
    rolloff_keys: Vec<(f32, f32)>,
}

/// Completed background audio decode/open (`load_in_background`).
enum BgAudioLoad {
    Pcm {
        token: u64,
        key: String,
        pcm: Option<Arc<Pcm16>>,
    },
    Stream {
        token: u64,
        file_key: Option<String>,
        file_bytes: Option<Arc<[u8]>>,
        opened: Option<(Source, Option<StreamFeed>)>,
    },
}

/// Play request waiting for a background load (`load_in_background`) to finish.
struct PendingBgPlay {
    token: u64,
    component: Option<ObjectId>,
    slot: usize,
    group: usize,
    looping: bool,
    playing: Arc<AtomicBool>,
    position_frames: Arc<AtomicU64>,
    params: VoiceParams,
}

#[derive(Clone, Copy)]
struct Listener {
    pos: Vec3,
    forward: Vec3,
    up: Vec3,
    velocity: Vec3,
}

/// Pre-normalized listener orthonormal basis computed once per frame instead of per voice.
#[derive(Clone, Copy)]
struct ListenerBasis {
    pos: Vec3,
    right: Vec3,
    up: Vec3,
    forward: Vec3,
    velocity: Vec3,
}

impl ListenerBasis {
    #[inline]
    fn from_listener(l: &Listener) -> Self {
        let forward = l.forward.normalize();
        let up = l.up.normalize();
        let right = up.cross(forward).normalize();
        Self { pos: l.pos, right, up, forward, velocity: l.velocity }
    }
}

struct Transition {
    from: BTreeMap<String, f32>,
    to: BTreeMap<String, f32>,
    time: f32,
    elapsed: f32,
}

pub struct AudioSystem {
    output: Option<Output>,
    failed: bool,
    enabled: bool,
    headless: bool,
    master: f32,
    muted: bool,
    listener_paused: bool,
    max_real_voices: usize,
    config: AudioConfig,
    /// Runtime multipliers per group (linear).
    group_volumes: HashMap<String, f32>,
    mixer: AudioMixerAsset,

    /// Compact 16-bit decoded PCM shared between voices playing the same clip (`"<file>"` or `"<file>|mono..."`).
    pcm_cache: HashMap<String, Arc<Pcm16>>,
    pcm_lru: HashMap<String, (u64, usize)>,
    pcm_cache_bytes: usize,
    pcm_cache_budget: usize,
    /// Import settings per clip path (read from the .meta once; dropped when the asset database changes).
    import_cache: HashMap<String, AudioImportSettings>,
    import_version: u64,
    /// File bytes of compressed-in-memory clips.
    file_cache: HashMap<String, Arc<[u8]>>,
    file_lru: HashMap<String, (u64, usize)>,
    file_cache_bytes: usize,
    file_cache_budget: usize,
    lru_clock: u64,

    /// Background clip decode/open queue (`AudioImportSettings::load_in_background`).
    bg_tx: Sender<BgAudioLoad>,
    bg_rx: Receiver<BgAudioLoad>,
    bg_next_token: u64,
    pending_bg: Vec<PendingBgPlay>,

    voices: BTreeMap<ObjectId, VoiceState>,
    live_streams: BTreeMap<ObjectId, LiveWriter>,
    capture: AudioCapture,
    one_shots: Vec<OneShotState>,
    listener: Listener,
    last_listener: Option<Vec3>,
    last_update: Instant,
    transition: Option<Transition>,
    /// Reusable per-frame scratch buffers (zero allocations in `update`).
    finished_scratch: Vec<ObjectId>,
    ranks_scratch: Vec<(ObjectId, i32, f32)>,
}

/// Runtime profiling counters for the audio engine (`FR-DIA-01`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AudioStats {
    pub active_voices: u32,
    pub virtual_voices: u32,
    pub one_shots: u32,
    pub max_voices: u32,
    pub sample_rate: u32,
    pub cached_clips: u32,
    pub pcm_bytes: u64,
    pub file_bytes: u64,
    pub underruns: u32,
    pub dsp_load_pct: f32,
}

impl AudioSystem {
    /// Returns live audio voice counts, decoded PCM / compressed file cache footprint, and DSP load metrics.
    pub fn stats(&self) -> AudioStats {
        let mut active_voices = 0u32;
        let mut virtual_voices = 0u32;
        for v in self.voices.values() {
            if v.playing.load(Ordering::Relaxed) {
                if v.virtualized {
                    virtual_voices += 1;
                } else {
                    active_voices += 1;
                }
            }
        }
        let one_shots = self.one_shots.iter().filter(|o| o.playing.load(Ordering::Relaxed)).count() as u32;
        let pcm_bytes: u64 = self.pcm_cache_bytes as u64;
        let file_bytes: u64 = self.file_cache_bytes as u64;
        zengine_core::mem_track::set_live(
            zengine_core::mem_track::MemTag::Audio,
            pcm_bytes.saturating_add(file_bytes),
            (self.pcm_cache.len() + self.file_cache.len()) as u64,
        );
        AudioStats {
            active_voices: active_voices + one_shots,
            virtual_voices,
            one_shots,
            max_voices: self.max_real_voices as u32,
            sample_rate: self.output.as_ref().map_or(0, |o| o.sample_rate),
            cached_clips: self.pcm_cache.len() as u32,
            pcm_bytes,
            file_bytes,
            underruns: 0,
            dsp_load_pct: 0.0,
        }
    }
}

impl Default for AudioSystem {
    fn default() -> Self {
        Self::new()
    }
}

fn pcm_key(file: &Path, mono: bool) -> String {
    format!("{}{}", file.display(), if mono { "|mono" } else { "" })
}

fn group_list(graph: &Graph) -> Vec<(String, f32)> {
    graph.groups.iter().map(|g| (g.name.clone(), g.volume_db)).collect()
}

// ---------------------------------------------------------------- device

/// The device callback: commands, render, conversion. Never locks, allocates or frees (the scratch buffer is
/// allocated here, larger device buffers are rendered in parts).
#[cfg(not(target_os = "emscripten"))]
fn build_stream<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut renderer: Renderer,
) -> Result<cpal::Stream, cpal::Error> {
    let channels = (config.channels as usize).max(1);
    let frames = match config.buffer_size {
        cpal::BufferSize::Fixed(n) => (n as usize).max(256),
        cpal::BufferSize::Default => CALLBACK_FRAMES,
    };
    let mut scratch = vec![0.0f32; frames * 2];
    device.build_output_stream(
        config,
        move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
            for part in data.chunks_mut(frames * channels) {
                let n = part.len() / channels;
                let s = &mut scratch[..n * 2];
                renderer.process(s);
                for (out, s) in part.chunks_mut(channels).zip(s.as_chunks::<2>().0) {
                    if channels == 1 {
                        out[0] = T::from_sample((s[0] + s[1]) * 0.5);
                    } else {
                        out[0] = T::from_sample(s[0]);
                        out[1] = T::from_sample(s[1]);
                        out[2..].iter_mut().for_each(|x| *x = T::from_sample(0.0f32));
                    }
                }
            }
        },
        |e: cpal::Error| log_warn!("Audio output error: {e}"),
        None,
    )
}

/// The default output device and its configuration (the graph runs at its rate).
#[cfg(not(target_os = "emscripten"))]
fn open_device_cfg(req: AudioConfig) -> Option<(cpal::Device, cpal::StreamConfig, SampleFormat)> {
    let device = cpal::default_host().default_output_device()?;
    let supported = device.default_output_config().ok()?;
    let format = supported.sample_format();
    let mut config: cpal::StreamConfig = supported.into();
    if req.sample_rate > 0 {
        config.sample_rate = req.sample_rate;
    }
    if req.dsp_buffer_size > 0 {
        config.buffer_size = cpal::BufferSize::Fixed(req.dsp_buffer_size);
    }
    Some((device, config, format))
}

#[cfg(not(target_os = "emscripten"))]
fn start_stream(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    format: SampleFormat,
    renderer: Renderer,
) -> Option<cpal::Stream> {
    let stream = match format {
        SampleFormat::F32 => build_stream::<f32>(device, config, renderer),
        SampleFormat::I16 => build_stream::<i16>(device, config, renderer),
        SampleFormat::U16 => build_stream::<u16>(device, config, renderer),
        SampleFormat::I32 => build_stream::<i32>(device, config, renderer),
        SampleFormat::F64 => build_stream::<f64>(device, config, renderer),
        _ => return None,
    }
    .ok()?;
    stream.play().ok()?;
    Some(stream)
}

// ---------------------------------------------------------------- 3D

/// miniaudio's attenuation models with rolloff 1 (distance clamped to min..max, gain 0..1).
fn attenuation(rolloff_mode: i32, distance: f32, min: f32, max: f32) -> f32 {
    if min >= max {
        return 1.0;
    }
    let d = distance.max(min).min(max);
    let g = if rolloff_mode == 1 {
        1.0 - (d - min) / (max - min)
    } else if d > 0.0 {
        min / d
    } else {
        1.0
    };
    g.clamp(0.0, 1.0)
}

/// Per-channel gains (attenuation and panning) and the Doppler pitch of a 3D source using a pre-normalized
/// listener basis and pre-computed `rel = pos - basis.pos` / `distance = rel.length()`.
#[inline]
fn spatialize_basis(
    basis: &ListenerBasis,
    rel: Vec3,
    distance: f32,
    velocity: Vec3,
    src: &AudioSource,
    min_channel_gain: f32,
    speed_of_sound: f32,
) -> ([f32; 2], f32) {
    // Custom rolloff: the curve is applied as the voice volume (C++: a linear model that never attenuates).
    let atten = if src.rolloff_mode == 2 {
        1.0
    } else {
        attenuation(src.rolloff_mode, distance, src.min_distance, src.max_distance)
    };
    let unit = if distance > 0.0 { rel * (1.0 / distance) } else { Vec3::ZERO };
    let local = Vec3::new(unit.dot(basis.right), unit.dot(basis.up), unit.dot(basis.forward));
    let h = std::f32::consts::FRAC_1_SQRT_2;
    let floor = min_channel_gain.clamp(0.0, 1.0);
    // Gain is reduced only on the side opposite the speaker (miniaudio's panning), never below the floor.
    let dl = (-local.x + local.z) * h;
    let dr = (local.x + local.z) * h;
    let pan = [
        atten * if dl >= 0.0 { 1.0 } else { (1.0 + dl).max(floor) },
        atten * if dr >= 0.0 { 1.0 } else { (1.0 + dr).max(floor) },
    ];
    (pan, doppler_pitch_with_dist(rel, distance, velocity, basis.velocity, src.doppler_level.max(0.0), speed_of_sound))
}

#[cfg(test)]
fn spatialize(l: &Listener, pos: Vec3, velocity: Vec3, src: &AudioSource) -> ([f32; 2], f32) {
    let basis = ListenerBasis::from_listener(l);
    let rel = pos - basis.pos;
    let dist = rel.length();
    spatialize_basis(&basis, rel, dist, velocity, src, MIN_CHANNEL_GAIN, SPEED_OF_SOUND)
}

/// `ma_doppler_pitch`: velocities projected on the source-to-listener axis (takes pre-computed `len = rel.length()`).
#[inline]
fn doppler_pitch_with_dist(
    rel: Vec3,
    len: f32,
    source_vel: Vec3,
    listener_vel: Vec3,
    factor: f32,
    speed_of_sound: f32,
) -> f32 {
    if len <= 0.0 || factor <= 0.0 {
        return 1.0;
    }
    let sos = speed_of_sound.clamp(10.0, 5000.0);
    let axis = rel * (-1.0 / len);
    let limit = sos / factor;
    let vls = axis.dot(listener_vel).min(limit);
    let vss = axis.dot(source_vel).min(limit);
    let den = (sos - factor * vss).max(1e-3);
    ((sos - factor * vls) / den).max(0.0)
}

#[cfg(test)]
fn doppler_pitch(rel: Vec3, source_vel: Vec3, listener_vel: Vec3, factor: f32) -> f32 {
    doppler_pitch_with_dist(rel, rel.length(), source_vel, listener_vel, factor, SPEED_OF_SOUND)
}

/// Parses a `custom_rolloff` JSON array (`[[d, g], ...]`) into flat `(distance, gain)` pairs once.
fn parse_custom_rolloff(curve: &Json, out: &mut Vec<(f32, f32)>) {
    out.clear();
    let Some(keys) = curve.as_array() else { return };
    out.reserve(keys.len());
    for k in keys {
        let Some(k) = k.as_array().filter(|k| k.len() >= 2) else { continue };
        let kd = k[0].as_f64().unwrap_or(0.0) as f32;
        let kg = k[1].as_f64().unwrap_or(0.0) as f32;
        out.push((kd, kg));
    }
}

/// Evaluates parsed custom rolloff keypoints at normalized distance `d`.
#[inline]
fn eval_custom_rolloff(keys: &[(f32, f32)], d: f32) -> f32 {
    if keys.is_empty() {
        return 1.0 - d.clamp(0.0, 1.0);
    }
    let (first_d, first_g) = keys[0];
    if d <= first_d {
        return first_g;
    }
    let (mut pd, mut pg) = (first_d, first_g);
    for &(kd, kg) in &keys[1..] {
        if d <= kd {
            return pg + (kg - pg) * ((d - pd) / (kd - pd).max(1e-6));
        }
        pd = kd;
        pg = kg;
    }
    pg
}

#[cfg(test)]
fn custom_rolloff(curve: &Json, d: f32) -> f32 {
    let mut keys = Vec::new();
    parse_custom_rolloff(curve, &mut keys);
    eval_custom_rolloff(&keys, d)
}

fn full_pcm_key(file: &Path, import: &AudioImportSettings) -> String {
    let mut key = pcm_key(file, import.force_to_mono);
    if import.sample_rate_override > 0 {
        key.push_str(&format!("|sr{}", import.sample_rate_override));
    }
    if import.normalize {
        key.push_str("|norm");
    }
    if import.quality < 0.999 {
        let pct = (import.quality.clamp(0.0, 1.0) * 100.0).round() as u32;
        key.push_str(&format!("|q{pct}"));
    }
    key
}

fn decode_pcm16(file: &Path, mono: bool, sr: u32, norm: bool, quality: f32) -> Option<Pcm16> {
    let mut pcm = decode_file(file, mono)?;
    if sr > 0 {
        pcm.resample(sr);
    }
    if norm {
        pcm.normalize();
    }
    if quality < 0.999 {
        pcm.quantize(quality);
    }
    Some(Pcm16::from_pcm(&pcm))
}

impl AudioSystem {
    pub fn new() -> Self {
        let (bg_tx, bg_rx) = mpsc::channel();
        Self {
            output: None,
            failed: false,
            enabled: true,
            headless: false,
            master: 1.0,
            muted: false,
            listener_paused: false,
            max_real_voices: 32,
            config: AudioConfig::default(),
            group_volumes: HashMap::new(),
            mixer: AudioMixerAsset::default(),
            pcm_cache: HashMap::new(),
            pcm_lru: HashMap::new(),
            pcm_cache_bytes: 0,
            pcm_cache_budget: DEFAULT_PCM_CACHE_BUDGET,
            import_cache: HashMap::new(),
            import_version: u64::MAX,
            file_cache: HashMap::new(),
            file_lru: HashMap::new(),
            file_cache_bytes: 0,
            file_cache_budget: DEFAULT_FILE_CACHE_BUDGET,
            lru_clock: 0,
            bg_tx,
            bg_rx,
            bg_next_token: 1,
            pending_bg: Vec::new(),
            voices: BTreeMap::new(),
            live_streams: BTreeMap::new(),
            capture: AudioCapture::new(),
            one_shots: Vec::new(),
            listener: Listener { pos: Vec3::ZERO, forward: Vec3::FORWARD, up: Vec3::UP, velocity: Vec3::ZERO },
            last_listener: None,
            last_update: Instant::now(),
            transition: None,
            finished_scratch: Vec::new(),
            ranks_scratch: Vec::new(),
        }
    }

    /// Sets the RAM budget in bytes for decoded 16-bit PCM clips (default [`DEFAULT_PCM_CACHE_BUDGET`]).
    pub fn set_pcm_cache_budget(&mut self, bytes: usize) {
        self.pcm_cache_budget = bytes;
        self.evict_pcm_cache("");
    }

    /// Sets the RAM budget in bytes for compressed-in-memory audio clip bytes (default [`DEFAULT_FILE_CACHE_BUDGET`]).
    pub fn set_file_cache_budget(&mut self, bytes: usize) {
        self.file_cache_budget = bytes;
        self.evict_file_cache("");
    }

    /// Clears cached PCM and compressed file buffers (currently playing voices retain their `Arc`s).
    pub fn clear_caches(&mut self) {
        self.pcm_cache.clear();
        self.pcm_lru.clear();
        self.pcm_cache_bytes = 0;
        self.file_cache.clear();
        self.file_lru.clear();
        self.file_cache_bytes = 0;
    }

    fn insert_pcm_cache(&mut self, key: String, pcm: Arc<Pcm16>) {
        if let Some((_, old)) = self.pcm_lru.remove(&key) {
            self.pcm_cache_bytes = self.pcm_cache_bytes.saturating_sub(old);
        }
        let bytes = pcm.bytes();
        self.lru_clock = self.lru_clock.wrapping_add(1);
        self.pcm_cache.insert(key.clone(), pcm);
        self.pcm_lru.insert(key.clone(), (self.lru_clock, bytes));
        self.pcm_cache_bytes = self.pcm_cache_bytes.saturating_add(bytes);
        if self.pcm_cache_bytes > self.pcm_cache_budget {
            self.evict_pcm_cache(&key);
        }
    }

    fn evict_pcm_cache(&mut self, keep: &str) {
        if self.pcm_cache_bytes <= self.pcm_cache_budget {
            return;
        }
        let mut cands: Vec<(String, bool, u64, usize)> = self
            .pcm_lru
            .iter()
            .filter(|(k, _)| k.as_str() != keep)
            .map(|(k, &(tick, bytes))| {
                let unref = self.pcm_cache.get(k).is_none_or(|arc| Arc::strong_count(arc) == 1);
                (k.clone(), unref, tick, bytes)
            })
            .collect();
        cands.sort_by_key(|&(_, unref, tick, _)| (!unref, tick));
        for (k, _, _, bytes) in cands {
            if self.pcm_cache_bytes <= self.pcm_cache_budget {
                break;
            }
            self.pcm_cache.remove(&k);
            self.pcm_lru.remove(&k);
            self.pcm_cache_bytes = self.pcm_cache_bytes.saturating_sub(bytes);
        }
    }

    fn insert_file_cache(&mut self, key: String, bytes_arc: Arc<[u8]>) {
        if let Some((_, old)) = self.file_lru.remove(&key) {
            self.file_cache_bytes = self.file_cache_bytes.saturating_sub(old);
        }
        let bytes = bytes_arc.len();
        self.lru_clock = self.lru_clock.wrapping_add(1);
        self.file_cache.insert(key.clone(), bytes_arc);
        self.file_lru.insert(key.clone(), (self.lru_clock, bytes));
        self.file_cache_bytes = self.file_cache_bytes.saturating_add(bytes);
        if self.file_cache_bytes > self.file_cache_budget {
            self.evict_file_cache(&key);
        }
    }

    fn evict_file_cache(&mut self, keep: &str) {
        if self.file_cache_bytes <= self.file_cache_budget {
            return;
        }
        let mut cands: Vec<(String, bool, u64, usize)> = self
            .file_lru
            .iter()
            .filter(|(k, _)| k.as_str() != keep)
            .map(|(k, &(tick, bytes))| {
                let unref = self.file_cache.get(k).is_none_or(|arc| Arc::strong_count(arc) == 1);
                (k.clone(), unref, tick, bytes)
            })
            .collect();
        cands.sort_by_key(|&(_, unref, tick, _)| (!unref, tick));
        for (k, _, _, bytes) in cands {
            if self.file_cache_bytes <= self.file_cache_budget {
                break;
            }
            self.file_cache.remove(&k);
            self.file_lru.remove(&k);
            self.file_cache_bytes = self.file_cache_bytes.saturating_sub(bytes);
        }
    }

    /// Harvests completed background audio loads (`load_in_background`) and starts any waiting voices.
    pub fn poll_background_loads(&mut self) -> usize {
        if self.pending_bg.is_empty() {
            return 0;
        }
        let mut started = 0usize;
        while let Ok(done) = self.bg_rx.try_recv() {
            let token = match &done {
                BgAudioLoad::Pcm { token, .. } | BgAudioLoad::Stream { token, .. } => *token,
            };
            let pending = self.pending_bg.iter().position(|p| p.token == token).map(|i| self.pending_bg.swap_remove(i));
            let opened = match done {
                BgAudioLoad::Pcm { key, pcm, .. } => {
                    if let Some(pcm) = pcm {
                        self.insert_pcm_cache(key, pcm.clone());
                        Some((Source::Pcm { pcm, pos: 0 }, None))
                    } else {
                        None
                    }
                }
                BgAudioLoad::Stream { file_key, file_bytes, opened, .. } => {
                    if let (Some(k), Some(b)) = (file_key, file_bytes) {
                        self.insert_file_cache(k, b);
                    }
                    opened
                }
            };
            let Some(p) = pending else { continue };
            let Some((source, feed)) = opened else {
                p.playing.store(false, Ordering::Relaxed);
                continue;
            };
            // Respect voices that were stopped or replaced while decoding in the background.
            let still_active = match p.component {
                Some(cid) => self.voices.get(&cid).is_some_and(|v| v.slot == p.slot),
                None => self.one_shots.iter().any(|o| o.slot == p.slot),
            };
            if !still_active {
                continue;
            }
            let src_rate = source.sample_rate();
            let live_params = match p.component {
                Some(cid) => {
                    if let Some(st) = self.voices.get_mut(&cid) {
                        st.source_sample_rate = src_rate;
                        st.sent = Some(st.params);
                        st.params
                    } else {
                        p.params
                    }
                }
                None => self.one_shots.iter().find(|o| o.slot == p.slot).map_or(p.params, |o| o.params),
            };
            if let Some(out) = &mut self.output {
                let mut v = Voice::with_position(
                    source,
                    p.group,
                    out.sample_rate,
                    p.playing.clone(),
                    p.position_frames.clone(),
                );
                v.params = live_params;
                v.looping = p.looping;
                out.send(Command::Play(p.slot, Box::new(v)));
                if let Some(feed) = feed {
                    out.streams.add(feed);
                }
                started += 1;
            }
        }
        started
    }

    pub fn has_pending_background_loads(&self) -> bool {
        !self.pending_bg.is_empty()
    }

    /// Disabled engines must not open a device on a script's first Play or mixer transition.
    /// This differs from headless audio, where the mixer is still pulled by read_frames.
    pub fn set_enabled(&mut self, enabled: bool) {
        if self.enabled == enabled {
            return;
        }
        self.enabled = enabled;
        if !enabled {
            self.shutdown();
        } else {
            self.failed = false;
        }
    }

    /// Without an output device the graph still runs; [`read_frames`](Self::read_frames) pulls interleaved stereo
    /// samples (tests). Takes effect at the next start.
    pub fn set_headless(&mut self, headless: bool) {
        self.headless = headless;
    }

    /// Updates runtime audio engine configuration (spatial/Doppler/stream settings apply live;
    /// sample rate and DSP buffer size apply when the output device starts).
    pub fn set_config(&mut self, config: AudioConfig) {
        self.config = config.clamped();
    }

    pub fn config(&self) -> AudioConfig {
        self.config
    }

    /// Starts the audio engine (lazily, on first play). False when no device is available (logged once; sound
    /// stays off).
    pub fn ensure_started(&mut self) -> bool {
        if !self.enabled {
            return false;
        }
        if self.output.is_some() {
            return true;
        }
        if self.failed {
            return false;
        }
        let device = if self.headless {
            None
        } else {
            #[cfg(not(target_os = "emscripten"))]
            let opened = open_device_cfg(self.config);
            #[cfg(target_os = "emscripten")]
            let opened = open_device();
            match opened {
                Some(d) => Some(d),
                None => return self.start_failed(),
            }
        };
        let sample_rate = device.as_ref().map_or(HEADLESS_RATE, |(_, config, _)| config.sample_rate);
        let graph = self.new_graph(sample_rate, INITIAL_SLOTS);
        let groups = group_list(&graph);
        let (commands, command_rx) = ring(QUEUE_SIZE);
        let (garbage_tx, garbage) = ring(QUEUE_SIZE);
        let renderer = Renderer::new(Box::new(graph), command_rx, garbage_tx);
        let (stream, renderer, streams) = match device {
            Some((device, config, format)) => match start_stream(&device, config, format, renderer) {
                // Web builds have no threads: the streams are filled every frame (see `update`).
                Some(s) if cfg!(target_os = "emscripten") => (Some(s), None, StreamHost::Inline(Streamer::default())),
                Some(s) => (Some(s), None, StreamHost::worker()),
                None => return self.start_failed(),
            },
            None => (None, Some(renderer), StreamHost::Inline(Streamer::default())),
        };
        self.output = Some(Output {
            _stream: stream,
            renderer,
            sample_rate,
            commands,
            garbage,
            pending: VecDeque::new(),
            streams,
            slots: INITIAL_SLOTS,
            free_slots: (0..INITIAL_SLOTS).rev().collect(),
            groups,
            zone: DEFAULT_ZONE,
        });
        self.voices.clear();
        self.one_shots.clear();
        self.transition = None;
        true
    }

    fn start_failed(&mut self) -> bool {
        log_warn!("Audio device unavailable; sound is disabled");
        self.failed = true;
        false
    }

    pub fn shutdown(&mut self) {
        // The device stops first (its callback owns the graph and the voices), then the streaming worker.
        self.capture.stop();
        self.live_streams.clear();
        drop(self.output.take());
        self.voices.clear();
        self.one_shots.clear();
        self.pending_bg.clear();
        self.transition = None;
    }

    /// Output rate (0 before the engine started).
    pub fn sample_rate(&self) -> u32 {
        self.output.as_ref().map_or(0, |o| o.sample_rate)
    }

    pub fn set_master_volume(&mut self, v: f32) {
        self.master = v.max(0.0);
        self.apply_master();
    }
    pub fn master_volume(&self) -> f32 {
        self.master
    }

    /// Editor "Mute Audio" (independent of the master volume).
    pub fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
        self.apply_master();
    }
    pub fn muted(&self) -> bool {
        self.muted
    }

    /// Global `AudioListener.pause`: pauses every source and one-shot without `ignore_listener_pause`.
    pub fn set_listener_pause(&mut self, paused: bool) {
        self.listener_paused = paused;
    }
    pub fn listener_pause(&self) -> bool {
        self.listener_paused
    }

    fn output_volume(&self) -> f32 {
        if self.muted { 0.0 } else { self.master }
    }

    fn apply_master(&mut self) {
        let v = self.output_volume();
        if let Some(out) = &mut self.output {
            out.send(Command::Volume(v));
        }
    }

    /// Runtime multiplier of a mixer group (linear, default 1), on top of the mixer's own volume.
    pub fn set_group_volume(&mut self, group: &str, v: f32) {
        let v = v.max(0.0);
        self.group_volumes.insert(group.to_owned(), v);
        if let Some(out) = &mut self.output
            && let Some(i) = out.find_group(group)
        {
            let gain = db_to_linear(out.groups[i].1) * v;
            out.send(Command::GroupGain(i, gain));
        }
    }

    pub fn group_volume(&self, group: &str) -> f32 {
        if group.is_empty() {
            return 1.0;
        }
        self.group_volumes.get(group).copied().unwrap_or(1.0)
    }

    pub fn set_max_real_voices(&mut self, n: usize) {
        self.max_real_voices = n.max(1);
    }

    /// Renders `out.len() / 2` interleaved stereo frames (headless only); returns the frames written.
    pub fn read_frames(&mut self, out: &mut [f32]) -> usize {
        if !self.headless {
            return 0;
        }
        self.poll_background_loads();
        let Some(o) = &mut self.output else { return 0 };
        let frames = out.len() / 2;
        for part in out[..frames * 2].chunks_mut(HEADLESS_CHUNK * 2) {
            o.flush();
            o.streams.pump();
            if let Some(r) = &mut o.renderer {
                r.process(part);
            }
        }
        o.flush();
        frames
    }

    // ------------------------------------------------------------------ mixer

    /// The project's mixer asset. Rebuilds the graph when running (playing voices stop).
    pub fn set_mixer(&mut self, mixer: &AudioMixerAsset) {
        self.mixer = mixer.clone();
        if self.output.is_some() {
            self.rebuild_graph();
        }
    }

    pub fn mixer(&self) -> &AudioMixerAsset {
        &self.mixer
    }

    /// The graph of the current mixer with the group and master volumes applied.
    fn new_graph(&self, sample_rate: u32, slots: usize) -> Graph {
        let mut g = Graph::new(sample_rate, &self.mixer, slots);
        for grp in &mut g.groups {
            grp.gain = db_to_linear(grp.volume_db) * self.group_volume(&grp.name);
        }
        g.volume = self.output_volume();
        g
    }

    /// New groups and effects from the mixer (voices stop: they were attached to the old groups).
    fn rebuild_graph(&mut self) {
        self.live_streams.clear();
        self.voices.clear();
        self.transition = None;
        let Some((rate, slots)) = self.output.as_ref().map(|o| (o.sample_rate, o.slots)) else { return };
        let graph = self.new_graph(rate, slots);
        if let Some(out) = &mut self.output {
            out.groups = group_list(&graph);
            out.free_slots = (0..slots).rev().collect();
            out.zone = DEFAULT_ZONE;
            out.send(Command::Graph(Box::new(graph)));
        }
    }

    fn resolve_key<'a>(&'a self, key_or_exposed: &'a str) -> &'a str {
        self.mixer.exposed.get(key_or_exposed).map_or(key_or_exposed, String::as_str)
    }

    fn apply_mixer_value(&mut self, key: &str, value: f32) {
        self.mixer.set(key, value);
        let Some((group, rest)) = key.split_once('.') else { return };
        let runtime = self.group_volume(group);
        let Some(out) = &mut self.output else { return };
        let Some(gi) = out.find_group(group) else { return };
        if rest == "volume" {
            out.groups[gi].1 = value;
            out.send(Command::GroupGain(gi, db_to_linear(value) * runtime));
            return;
        }
        let Some((idx, _)) = rest.split_once('.') else { return };
        // The effect index counts the asset's effects; the runtime chain only has the non-bypassed ones.
        let Some(asset) = self.mixer.find(group) else { return };
        let asset_idx = atoi(idx);
        let Some(fx) = asset.effects.get(asset_idx).filter(|fx| !fx.bypass) else { return };
        let runtime_idx = asset.effects[..asset_idx].iter().filter(|e| !e.bypass).count();
        let Some(params) = EffectParams::new(&fx.effect_type, &fx.params) else { return };
        out.send(Command::Effect { group: gi, index: runtime_idx, params });
    }

    /// Sets a mixer value by key ("SFX.volume", "SFX.0.cutoff") or exposed name; false for unknown keys.
    pub fn set_mixer_value(&mut self, key_or_exposed: &str, value: f32) -> bool {
        let key = self.resolve_key(key_or_exposed).to_owned();
        if self.mixer.get(&key).is_none() {
            return false;
        }
        self.apply_mixer_value(&key, value);
        true
    }

    pub fn get_mixer_value(&self, key_or_exposed: &str) -> Option<f32> {
        self.mixer.get(self.resolve_key(key_or_exposed))
    }

    /// Moves the mixer values to a snapshot's over `seconds` (at once for 0); false for unknown snapshots.
    pub fn transition_to_snapshot(&mut self, name: &str, seconds: f32) -> bool {
        let Some(snap) = self.mixer.snapshots.iter().rev().find(|s| s.name == name).cloned() else { return false };
        if self.output.is_none() {
            self.ensure_started();
        }
        if self.output.is_none() {
            for (k, v) in &snap.values {
                self.mixer.set(k, *v);
            }
            return true;
        }
        let time = seconds.max(0.0);
        if time <= 0.0 {
            for (k, v) in &snap.values {
                self.apply_mixer_value(k, *v);
            }
            self.transition = None;
        } else {
            self.transition = Some(Transition { from: self.mixer.values(), to: snap.values, time, elapsed: 0.0 });
        }
        true
    }

    // ------------------------------------------------------------------ playback

    /// Plays the "playOnAwake" sources.
    pub fn begin_play(&mut self, scene: &Scene, db: &AssetDatabase) {
        self.play_on_awake(scene, db, None);
    }

    /// Starts only sources belonging to the newly loaded scene, preserving live voices in other scenes.
    pub fn play_on_awake(&mut self, scene: &Scene, db: &AssetDatabase, handle: Option<i32>) {
        for &id in scene.view::<AudioSource>().iter() {
            let (Some(entry), Some(src)) = (scene.component(id), scene.get_as::<AudioSource>(id)) else { continue };
            if src.play_on_awake
                && entry.enabled
                && scene.active_in_hierarchy(entry.owner)
                && !src.clip.is_empty()
                && handle.is_none_or(|h| scene.get(entry.owner).is_some_and(|g| g.scene_handle == h))
            {
                self.play(scene, db, id);
            }
        }
    }

    /// Stops everything.
    pub fn end_play(&mut self) {
        if let Some(out) = &mut self.output {
            for state in self.voices.values() {
                out.send(Command::Stop(state.slot));
                out.free_slots.push(state.slot);
            }
            for os in &self.one_shots {
                out.send(Command::Stop(os.slot));
                out.free_slots.push(os.slot);
            }
            out.zone[0] = 0.0;
            let [wet, room_size, damping] = out.zone;
            out.send(Command::Zone { wet, room_size, damping });
        }
        self.voices.clear();
        self.one_shots.clear();
        self.pending_bg.clear();
        self.listener_paused = false;
        self.last_listener = None;
    }

    /// Decodes the decompress-on-load clips of the scene's audio sources on worker threads (scene loading) instead
    /// of at their first play (a hitch on the main thread).
    pub fn prefetch(&mut self, scene: &Scene, db: &AssetDatabase) {
        let mut jobs: Vec<(PathBuf, bool, u32, bool, f32, String)> = Vec::new();
        let mut seen = HashSet::new();
        for (_, src) in scene.iter::<AudioSource>() {
            if src.clip.is_empty() {
                continue;
            }
            let rel = db.path_from_ref(&src.clip);
            if rel.is_empty() {
                continue;
            }
            let import = audio_import_settings(db, &rel);
            if import.load_type != LoadType::DecompressOnLoad || !import.preload_audio_data {
                continue;
            }
            let file = db.absolute_path(&rel);
            let key = full_pcm_key(&file, &import);
            if self.pcm_cache.contains_key(&key) || !seen.insert(key.clone()) {
                continue;
            }
            jobs.push((file, import.force_to_mono, import.sample_rate_override, import.normalize, import.quality, key));
        }
        if jobs.is_empty() {
            return;
        }
        let next = AtomicUsize::new(0);
        let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).min(jobs.len());
        // Web builds have no threads: one clip after the other.
        let results: Vec<(usize, Option<Pcm16>)> = if cfg!(target_os = "emscripten") {
            jobs.iter()
                .enumerate()
                .map(|(i, (file, mono, sr, norm, qual, _))| (i, decode_pcm16(file, *mono, *sr, *norm, *qual)))
                .collect()
        } else {
            std::thread::scope(|s| {
                let handles: Vec<_> = (0..workers)
                    .map(|_| {
                        s.spawn(|| {
                            let mut out = Vec::new();
                            loop {
                                let i = next.fetch_add(1, Ordering::Relaxed);
                                let Some((file, mono, sr, norm, qual, _)) = jobs.get(i) else { break };
                                out.push((i, decode_pcm16(file, *mono, *sr, *norm, *qual)));
                            }
                            out
                        })
                    })
                    .collect();
                handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
            })
        };
        for (i, pcm) in results {
            if let Some(pcm) = pcm {
                self.insert_pcm_cache(jobs[i].5.clone(), Arc::new(pcm));
            }
        }
    }

    fn decode(&mut self, file: &Path, import: &AudioImportSettings) -> Option<Arc<Pcm16>> {
        let key = full_pcm_key(file, import);
        if let Some(p) = self.pcm_cache.get(&key) {
            let out = p.clone();
            if let Some(entry) = self.pcm_lru.get_mut(&key) {
                self.lru_clock = self.lru_clock.wrapping_add(1);
                entry.0 = self.lru_clock;
            }
            return Some(out);
        }
        let pcm = Arc::new(decode_pcm16(
            file,
            import.force_to_mono,
            import.sample_rate_override,
            import.normalize,
            import.quality,
        )?);
        self.insert_pcm_cache(key, pcm.clone());
        Some(pcm)
    }

    /// Spawns background decoding/opening for clips with `load_in_background == true`.
    fn spawn_bg_open(&mut self, file: PathBuf, import: AudioImportSettings, looping: bool, pending: PendingBgPlay) {
        let token = pending.token;
        let tx = self.bg_tx.clone();
        let ahead = self.config.stream_ahead_seconds;
        let cached_bytes = if import.load_type == LoadType::CompressedInMemory {
            let k = file.to_string_lossy().into_owned();
            if let Some(b) = self.file_cache.get(&k) {
                if let Some(entry) = self.file_lru.get_mut(&k) {
                    self.lru_clock = self.lru_clock.wrapping_add(1);
                    entry.0 = self.lru_clock;
                }
                Some((k, b.clone()))
            } else {
                None
            }
        } else {
            None
        };
        self.pending_bg.push(pending);
        JobSystem::get().submit(move || match import.load_type {
            LoadType::DecompressOnLoad => {
                let key = full_pcm_key(&file, &import);
                let pcm = decode_pcm16(
                    &file,
                    import.force_to_mono,
                    import.sample_rate_override,
                    import.normalize,
                    import.quality,
                )
                .map(Arc::new);
                let _ = tx.send(BgAudioLoad::Pcm { token, key, pcm });
            }
            LoadType::CompressedInMemory => {
                let (file_key, file_bytes, bytes_arc) = match cached_bytes {
                    Some((_, b)) => (None, None, Some(b)),
                    None => match files::read_binary_file(&file).ok() {
                        Some(raw) => {
                            let arc: Arc<[u8]> = raw.into();
                            (Some(file.to_string_lossy().into_owned()), Some(arc.clone()), Some(arc))
                        }
                        None => (None, None, None),
                    },
                };
                let opened = bytes_arc.and_then(|bytes| {
                    let ext = file.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
                    let dec = StreamDecoder::open(Origin::Memory(bytes, ext), import.force_to_mono)?;
                    let (reader, mut feed) = stream::open_with_ahead(dec, looping, ahead);
                    let more = feed.fill(feed.samples_for(PREFILL_SECONDS));
                    Some((Source::Stream(Box::new(reader)), more.then_some(feed)))
                });
                let _ = tx.send(BgAudioLoad::Stream { token, file_key, file_bytes, opened });
            }
            LoadType::Streaming => {
                let opened = StreamDecoder::open(Origin::File(file), import.force_to_mono).map(|dec| {
                    let (reader, mut feed) = stream::open_with_ahead(dec, looping, ahead);
                    let more = feed.fill(feed.samples_for(PREFILL_SECONDS));
                    (Source::Stream(Box::new(reader)), more.then_some(feed))
                });
                let _ = tx.send(BgAudioLoad::Stream { token, file_key: None, file_bytes: None, opened });
            }
        });
    }

    /// The voice source of a clip, and the feed that decodes ahead for streamed load types.
    fn open_source(
        &mut self,
        file: &Path,
        import: &AudioImportSettings,
        looping: bool,
    ) -> Option<(Source, Option<StreamFeed>)> {
        let mono = import.force_to_mono;
        let origin = match import.load_type {
            LoadType::DecompressOnLoad => return Some((Source::Pcm { pcm: self.decode(file, import)?, pos: 0 }, None)),
            LoadType::CompressedInMemory => {
                let key = file.to_string_lossy().into_owned();
                let bytes = match self.file_cache.get(&key) {
                    Some(b) => {
                        let out = b.clone();
                        if let Some(entry) = self.file_lru.get_mut(&key) {
                            self.lru_clock = self.lru_clock.wrapping_add(1);
                            entry.0 = self.lru_clock;
                        }
                        out
                    }
                    None => {
                        let b: Arc<[u8]> = files::read_binary_file(file).ok()?.into();
                        self.insert_file_cache(key, b.clone());
                        b
                    }
                };
                let ext = file.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
                Origin::Memory(bytes, ext)
            }
            // Streamed from disk.
            LoadType::Streaming => Origin::File(file.to_owned()),
        };
        let (reader, mut feed) =
            stream::open_with_ahead(StreamDecoder::open(origin, mono)?, looping, self.config.stream_ahead_seconds);
        // The start is decoded here so the voice sounds at once; the streaming worker keeps ahead from there.
        let more = feed.fill(feed.samples_for(PREFILL_SECONDS));
        Some((Source::Stream(Box::new(reader)), more.then_some(feed)))
    }

    /// Plays an AudioSource component (restarting it when it is playing).
    pub fn play(&mut self, scene: &Scene, db: &AssetDatabase, component: ObjectId) -> bool {
        let Some(src) = scene.get_as::<AudioSource>(component).filter(|s| !s.clip.is_empty()) else { return false };
        let Some(owner) = scene.component_owner(component) else { return false };
        if !self.ensure_started() {
            return false;
        }
        self.stop(component);

        let rel = db.path_from_ref(&src.clip);
        if rel.is_empty() {
            log_warn!("AudioSource: clip not found");
            return false;
        }
        let file = db.absolute_path(&rel);
        if self.import_version != db.version() {
            self.import_cache.clear();
            self.import_version = db.version();
        }
        let import = self.import_cache.entry(rel.clone()).or_insert_with(|| audio_import_settings(db, &rel)).clone();

        let spatial = src.spatial_blend > 0.01;
        let pos = scene.position(owner);
        let gain = if src.mute { 0.0 } else { src.volume };
        let effective_paused = self.listener_paused && !src.ignore_listener_pause;
        let mut params = VoiceParams { volume: gain, pitch: src.pitch, paused: effective_paused, ..Default::default() };
        let mut rolloff_keys = Vec::new();
        let rolloff_stamp = (scene.uid(), scene.component_type_version::<AudioSource>());
        if src.rolloff_mode == 2 {
            parse_custom_rolloff(&src.custom_rolloff, &mut rolloff_keys);
        }
        if spatial {
            let basis = ListenerBasis::from_listener(&self.listener);
            let rel_v = pos - basis.pos;
            let dist = rel_v.length();
            (params.pan, params.doppler) = spatialize_basis(
                &basis,
                rel_v,
                dist,
                Vec3::ZERO,
                src,
                self.config.min_channel_gain,
                self.config.speed_of_sound,
            );
            if src.rolloff_mode == 2 {
                params.volume *=
                    eval_custom_rolloff(&rolloff_keys, (dist / src.max_distance.max(1e-3)).clamp(0.0, 1.0));
            }
        }

        // Background decode/open path when `load_in_background` is enabled and clip is not already cached as PCM.
        let need_bg = import.load_in_background
            && (import.load_type != LoadType::DecompressOnLoad
                || !self.pcm_cache.contains_key(&full_pcm_key(&file, &import)));
        if need_bg {
            let Some(out) = &mut self.output else { return false };
            let group = out.find_group(if src.group.is_empty() { "Master" } else { &src.group }).unwrap_or(0);
            let slot = out.alloc_slot();
            let playing = Arc::new(AtomicBool::new(true));
            let position_frames = Arc::new(AtomicU64::new(0));
            let token = self.bg_next_token;
            self.bg_next_token = self.bg_next_token.wrapping_add(1);
            self.voices.insert(
                component,
                VoiceState {
                    slot,
                    playing: playing.clone(),
                    position_frames: position_frames.clone(),
                    source_sample_rate: out.sample_rate,
                    paused: false,
                    params,
                    sent: Some(params),
                    gain: params.volume,
                    last_pos: spatial.then_some(pos),
                    virtualized: false,
                    audibility: 1.0,
                    rolloff_stamp,
                    rolloff_keys,
                },
            );
            self.spawn_bg_open(
                file,
                import,
                src.looping,
                PendingBgPlay {
                    token,
                    component: Some(component),
                    slot,
                    group,
                    looping: src.looping,
                    playing,
                    position_frames,
                    params,
                },
            );
            if JobSystem::get().worker_count() == 0 {
                self.poll_background_loads();
            }
            return true;
        }

        let Some((source, feed)) = self.open_source(&file, &import, src.looping) else {
            log_warn!("AudioSource: failed to open '{rel}'");
            return false;
        };
        let source_sample_rate = source.sample_rate();
        let Some(out) = &mut self.output else { return false };
        let group = out.find_group(if src.group.is_empty() { "Master" } else { &src.group }).unwrap_or(0);
        let slot = out.alloc_slot();
        let playing = Arc::new(AtomicBool::new(true));
        let position_frames = Arc::new(AtomicU64::new(0));
        let mut v = Voice::with_position(source, group, out.sample_rate, playing.clone(), position_frames.clone());
        v.params = params;
        v.looping = src.looping;
        out.send(Command::Play(slot, Box::new(v)));
        if let Some(feed) = feed {
            out.streams.add(feed);
        }
        self.voices.insert(
            component,
            VoiceState {
                slot,
                playing,
                position_frames,
                source_sample_rate,
                paused: false,
                params,
                sent: Some(params),
                gain: params.volume,
                last_pos: spatial.then_some(pos),
                virtualized: false,
                audibility: 1.0,
                rolloff_stamp,
                rolloff_keys,
            },
        );
        true
    }

    /// Plays an overlapping clip through an AudioSource without stopping its primary voice or other one-shots.
    pub fn play_one_shot(
        &mut self,
        scene: &Scene,
        db: &AssetDatabase,
        component: ObjectId,
        clip_ref: &str,
        volume_scale: f32,
    ) -> bool {
        if clip_ref.is_empty() {
            return false;
        }
        let Some(src) = scene.get_as::<AudioSource>(component).cloned() else { return false };
        let Some(owner) = scene.component_owner(component) else { return false };
        if !self.ensure_started() {
            return false;
        }
        let rel = db.path_from_ref(clip_ref);
        if rel.is_empty() {
            return false;
        }
        let file = db.absolute_path(&rel);
        if self.import_version != db.version() {
            self.import_cache.clear();
            self.import_version = db.version();
        }
        let import = self.import_cache.entry(rel.clone()).or_insert_with(|| audio_import_settings(db, &rel)).clone();

        let spatial = src.spatial_blend > 0.01;
        let pos = scene.position(owner);
        let scale = volume_scale.max(0.0);
        let gain = if src.mute { 0.0 } else { src.volume * scale };
        let effective_paused = self.listener_paused && !src.ignore_listener_pause;
        let mut params = VoiceParams { volume: gain, pitch: src.pitch, paused: effective_paused, ..Default::default() };
        let mut rolloff_keys = Vec::new();
        let rolloff_stamp = (scene.uid(), scene.component_type_version::<AudioSource>());
        if src.rolloff_mode == 2 {
            parse_custom_rolloff(&src.custom_rolloff, &mut rolloff_keys);
        }
        if spatial {
            let basis = ListenerBasis::from_listener(&self.listener);
            let rel_v = pos - basis.pos;
            let dist = rel_v.length();
            (params.pan, params.doppler) = spatialize_basis(
                &basis,
                rel_v,
                dist,
                Vec3::ZERO,
                &src,
                self.config.min_channel_gain,
                self.config.speed_of_sound,
            );
            if src.rolloff_mode == 2 {
                params.volume *=
                    eval_custom_rolloff(&rolloff_keys, (dist / src.max_distance.max(1e-3)).clamp(0.0, 1.0));
            }
        }
        let need_bg = import.load_in_background
            && (import.load_type != LoadType::DecompressOnLoad
                || !self.pcm_cache.contains_key(&full_pcm_key(&file, &import)));
        if need_bg {
            let Some(out) = &mut self.output else { return false };
            let group = out.find_group(if src.group.is_empty() { "Master" } else { &src.group }).unwrap_or(0);
            let slot = out.alloc_slot();
            let playing = Arc::new(AtomicBool::new(true));
            let token = self.bg_next_token;
            self.bg_next_token = self.bg_next_token.wrapping_add(1);
            self.one_shots.push(OneShotState {
                slot,
                playing: playing.clone(),
                owner_comp: Some(component),
                fixed_pos: None,
                volume_scale: scale,
                ignore_listener_pause: src.ignore_listener_pause,
                spatial_blend: src.spatial_blend,
                min_distance: src.min_distance,
                max_distance: src.max_distance,
                rolloff_mode: src.rolloff_mode,
                params,
                sent: Some(params),
                rolloff_stamp,
                rolloff_keys,
            });
            self.spawn_bg_open(
                file,
                import,
                false,
                PendingBgPlay {
                    token,
                    component: None,
                    slot,
                    group,
                    looping: false,
                    playing,
                    position_frames: Arc::new(AtomicU64::new(0)),
                    params,
                },
            );
            if JobSystem::get().worker_count() == 0 {
                self.poll_background_loads();
            }
            return true;
        }

        let Some((source, feed)) = self.open_source(&file, &import, false) else { return false };
        let Some(out) = &mut self.output else { return false };
        let group = out.find_group(if src.group.is_empty() { "Master" } else { &src.group }).unwrap_or(0);
        let slot = out.alloc_slot();
        let playing = Arc::new(AtomicBool::new(true));
        let mut v = Voice::new(source, group, out.sample_rate, playing.clone());
        v.params = params;
        out.send(Command::Play(slot, Box::new(v)));
        if let Some(feed) = feed {
            out.streams.add(feed);
        }
        self.one_shots.push(OneShotState {
            slot,
            playing,
            owner_comp: Some(component),
            fixed_pos: None,
            volume_scale: scale,
            ignore_listener_pause: src.ignore_listener_pause,
            spatial_blend: src.spatial_blend,
            min_distance: src.min_distance,
            max_distance: src.max_distance,
            rolloff_mode: src.rolloff_mode,
            params,
            sent: Some(params),
            rolloff_stamp,
            rolloff_keys,
        });
        true
    }

    /// Plays a 3D one-shot clip at world `position` without creating a temporary GameObject.
    pub fn play_clip_at_point(&mut self, db: &AssetDatabase, clip_ref: &str, position: Vec3, volume: f32) -> bool {
        if clip_ref.is_empty() {
            return false;
        }
        if !self.ensure_started() {
            return false;
        }
        let rel = db.path_from_ref(clip_ref);
        if rel.is_empty() {
            return false;
        }
        let file = db.absolute_path(&rel);
        if self.import_version != db.version() {
            self.import_cache.clear();
            self.import_version = db.version();
        }
        let import = self.import_cache.entry(rel.clone()).or_insert_with(|| audio_import_settings(db, &rel)).clone();

        let gain = volume.clamp(0.0, 1.0);
        let dummy = AudioSource { spatial_blend: 1.0, volume: gain, ..Default::default() };
        let mut params = VoiceParams { volume: gain, pitch: 1.0, paused: self.listener_paused, ..Default::default() };
        let basis = ListenerBasis::from_listener(&self.listener);
        let rel_v = position - basis.pos;
        let dist = rel_v.length();
        (params.pan, params.doppler) = spatialize_basis(
            &basis,
            rel_v,
            dist,
            Vec3::ZERO,
            &dummy,
            self.config.min_channel_gain,
            self.config.speed_of_sound,
        );

        let need_bg = import.load_in_background
            && (import.load_type != LoadType::DecompressOnLoad
                || !self.pcm_cache.contains_key(&full_pcm_key(&file, &import)));
        if need_bg {
            let Some(out) = &mut self.output else { return false };
            let slot = out.alloc_slot();
            let playing = Arc::new(AtomicBool::new(true));
            let token = self.bg_next_token;
            self.bg_next_token = self.bg_next_token.wrapping_add(1);
            self.one_shots.push(OneShotState {
                slot,
                playing: playing.clone(),
                owner_comp: None,
                fixed_pos: Some(position),
                volume_scale: gain,
                ignore_listener_pause: false,
                spatial_blend: 1.0,
                min_distance: dummy.min_distance,
                max_distance: dummy.max_distance,
                rolloff_mode: dummy.rolloff_mode,
                params,
                sent: Some(params),
                rolloff_stamp: (0, 0),
                rolloff_keys: Vec::new(),
            });
            self.spawn_bg_open(
                file,
                import,
                false,
                PendingBgPlay {
                    token,
                    component: None,
                    slot,
                    group: 0,
                    looping: false,
                    playing,
                    position_frames: Arc::new(AtomicU64::new(0)),
                    params,
                },
            );
            if JobSystem::get().worker_count() == 0 {
                self.poll_background_loads();
            }
            return true;
        }

        let Some((source, feed)) = self.open_source(&file, &import, false) else { return false };
        let Some(out) = &mut self.output else { return false };
        let slot = out.alloc_slot();
        let playing = Arc::new(AtomicBool::new(true));
        let mut v = Voice::new(source, 0, out.sample_rate, playing.clone());
        v.params = params;
        out.send(Command::Play(slot, Box::new(v)));
        if let Some(feed) = feed {
            out.streams.add(feed);
        }
        self.one_shots.push(OneShotState {
            slot,
            playing,
            owner_comp: None,
            fixed_pos: Some(position),
            volume_scale: gain,
            ignore_listener_pause: false,
            spatial_blend: 1.0,
            min_distance: dummy.min_distance,
            max_distance: dummy.max_distance,
            rolloff_mode: dummy.rolloff_mode,
            params,
            sent: Some(params),
            rolloff_stamp: (0, 0),
            rolloff_keys: Vec::new(),
        });
        true
    }

    pub fn pause(&mut self, component: ObjectId) {
        if let Some(state) = self.voices.get_mut(&component) {
            state.paused = true;
            state.params.paused = true;
            if let Some(out) = &mut self.output
                && out.try_send(Command::Voice(state.slot, state.params))
            {
                state.sent = Some(state.params);
            }
        }
    }

    pub fn unpause(&mut self, component: ObjectId) {
        if let Some(state) = self.voices.get_mut(&component) {
            state.paused = false;
            state.params.paused = self.listener_paused;
            if let Some(out) = &mut self.output
                && out.try_send(Command::Voice(state.slot, state.params))
            {
                state.sent = Some(state.params);
            }
        }
    }

    /// Current playback time in seconds (0 when stopped).
    pub fn playback_time(&self, component: ObjectId) -> f32 {
        let Some(state) = self.voices.get(&component) else { return 0.0 };
        state.position_frames.load(Ordering::Relaxed) as f32 / state.source_sample_rate.max(1) as f32
    }

    /// Seeks a playing or paused AudioSource to `seconds`.
    pub fn set_playback_time(&mut self, component: ObjectId, seconds: f32) {
        let Some(state) = self.voices.get(&component) else { return };
        let frame = (seconds.max(0.0) * state.source_sample_rate.max(1) as f32).round() as usize;
        state.position_frames.store(frame as u64, Ordering::Relaxed);
        if let Some(out) = &mut self.output {
            out.send(Command::Seek(state.slot, frame));
        }
    }

    pub fn stop(&mut self, component: ObjectId) {
        if let Some(writer) = self.live_streams.remove(&component) {
            writer.stop();
        }
        if let Some(state) = self.voices.remove(&component) {
            self.pending_bg.retain(|p| p.component != Some(component));
            if let Some(out) = &mut self.output {
                out.send(Command::Stop(state.slot));
                out.free_slots.push(state.slot);
            }
        }
    }

    // ------------------------------------------------------------------ live PCM streams (voice chat)

    /// Starts a live PCM stream on an `AudioSource` component (inherits 3D spatialization, rolloff, Doppler,
    /// reverb zones, mixer group and effects). Replaces any currently playing clip or stream on `component`.
    pub fn start_stream(&mut self, scene: &Scene, component: ObjectId, sample_rate: u32, channels: u16) -> bool {
        let Some(src) = scene.get_as::<AudioSource>(component) else { return false };
        let Some(owner) = scene.component_owner(component) else { return false };
        if !self.ensure_started() {
            return false;
        }
        self.stop(component);

        let sr = sample_rate.clamp(8000, 192_000);
        let ch = channels.clamp(1, 2);
        let (writer, reader) = live::open(sr, ch);

        let spatial = src.spatial_blend > 0.01;
        let pos = scene.position(owner);
        let gain = if src.mute { 0.0 } else { src.volume };
        let effective_paused = self.listener_paused && !src.ignore_listener_pause;
        let mut params = VoiceParams { volume: gain, pitch: src.pitch, paused: effective_paused, ..Default::default() };
        let mut rolloff_keys = Vec::new();
        let rolloff_stamp = (scene.uid(), scene.component_type_version::<AudioSource>());
        if src.rolloff_mode == 2 {
            parse_custom_rolloff(&src.custom_rolloff, &mut rolloff_keys);
        }
        if spatial {
            let basis = ListenerBasis::from_listener(&self.listener);
            let rel_v = pos - basis.pos;
            let dist = rel_v.length();
            (params.pan, params.doppler) = spatialize_basis(
                &basis,
                rel_v,
                dist,
                Vec3::ZERO,
                src,
                self.config.min_channel_gain,
                self.config.speed_of_sound,
            );
            if src.rolloff_mode == 2 {
                params.volume *=
                    eval_custom_rolloff(&rolloff_keys, (dist / src.max_distance.max(1e-3)).clamp(0.0, 1.0));
            }
        }

        let Some(out) = &mut self.output else { return false };
        let group = out.find_group(if src.group.is_empty() { "Master" } else { &src.group }).unwrap_or(0);
        let slot = out.alloc_slot();
        let playing = Arc::new(AtomicBool::new(true));
        let position_frames = Arc::new(AtomicU64::new(0));
        let mut v = Voice::with_position(
            Source::Live(Box::new(reader)),
            group,
            out.sample_rate,
            playing.clone(),
            position_frames.clone(),
        );
        v.params = params;
        out.send(Command::Play(slot, Box::new(v)));

        self.live_streams.insert(component, writer);
        self.voices.insert(
            component,
            VoiceState {
                slot,
                playing,
                position_frames,
                source_sample_rate: sr,
                paused: false,
                params,
                sent: Some(params),
                gain: params.volume,
                last_pos: spatial.then_some(pos),
                virtualized: false,
                audibility: params.volume,
                rolloff_stamp,
                rolloff_keys,
            },
        );
        true
    }

    /// Pushes interleaved `f32` PCM samples into an active live stream on `component`.
    pub fn push_stream_samples(&mut self, component: ObjectId, samples: &[f32]) -> usize {
        let Some(writer) = self.live_streams.get_mut(&component) else { return 0 };
        writer.push(samples)
    }

    /// Stops an active live stream on `component`.
    pub fn stop_stream(&mut self, component: ObjectId) {
        self.stop(component);
    }

    /// Buffered frames waiting to play on `component`'s live stream (`None` if no live stream is active).
    pub fn stream_buffered_frames(&mut self, component: ObjectId) -> Option<usize> {
        let writer = self.live_streams.get_mut(&component)?;
        if writer.is_abandoned() {
            return None;
        }
        Some(writer.buffered_frames())
    }

    /// True if `component` currently has an active live PCM stream.
    pub fn is_stream_active(&self, component: ObjectId) -> bool {
        self.live_streams.get(&component).is_some_and(|w| !w.is_abandoned())
    }

    // ------------------------------------------------------------------ microphone capture

    /// Lists available audio input device names.
    pub fn mic_devices(&self) -> Vec<String> {
        self.capture.devices(self.headless)
    }

    /// Starts microphone capture at `target_sample_rate` (Hz, mono `f32`). Returns the actual sample rate.
    pub fn mic_start(&mut self, device: Option<&str>, target_sample_rate: u32) -> Result<u32, String> {
        self.capture.start(device, target_sample_rate, self.headless)
    }

    /// Stops active microphone capture.
    pub fn mic_stop(&mut self) {
        self.capture.stop();
    }

    pub fn mic_is_recording(&self) -> bool {
        self.capture.is_recording()
    }

    pub fn mic_sample_rate(&self) -> u32 {
        self.capture.sample_rate()
    }

    /// Reads newly captured mono `f32` samples into `out`; returns sample count read.
    pub fn mic_read(&mut self, out: &mut [f32]) -> usize {
        self.capture.read(out)
    }

    /// Injects mono `f32` samples into a headless microphone capture (for deterministic tests / loopback).
    pub fn mic_inject(&mut self, samples: &[f32]) -> usize {
        self.capture.inject(samples)
    }

    pub fn is_playing(&self, component: ObjectId) -> bool {
        self.voices.get(&component).is_some_and(|v| v.playing.load(Ordering::Relaxed) && !v.paused)
    }

    /// Playing but silenced by the voice limit.
    pub fn is_virtual(&self, component: ObjectId) -> bool {
        self.voices.get(&component).is_some_and(|v| v.virtualized)
    }

    // ------------------------------------------------------------------ per frame

    /// Listener, 3D positions, Doppler, rolloff, voice limit, reverb zones and snapshot transitions.
    pub fn update(&mut self, scene: &Scene) {
        if self.output.is_none() {
            return;
        }
        self.poll_background_loads();
        if let Some(out) = &mut self.output {
            out.flush();
            if cfg!(target_os = "emscripten") {
                out.streams.pump();
            }
        }
        let now = Instant::now();
        let dt = (now - self.last_update).as_secs_f32().clamp(1e-4, 0.25);
        self.last_update = now;

        // The listener follows the first active AudioListener, or the main camera (no per-frame Vec copy).
        let mut lt = scene.view::<AudioListener>().iter().find_map(|&c| {
            let e = scene.component(c)?;
            (e.enabled && scene.active_in_hierarchy(e.owner)).then_some(e.owner)
        });
        if lt.is_none() {
            for (go, _) in scene.first_of_each::<Camera>() {
                if scene.active_in_hierarchy(go) {
                    lt = Some(go);
                    if scene.get(go).is_some_and(|o| o.tag == "MainCamera") {
                        break;
                    }
                }
            }
        }
        let mut lp = Vec3::ZERO;
        if let Some(lt) = lt {
            lp = scene.position(lt);
            let velocity = self.last_listener.map_or(Vec3::ZERO, |last| (lp - last) * (1.0 / dt));
            self.listener = Listener { pos: lp, forward: scene.forward(lt), up: scene.up(lt), velocity };
            self.last_listener = Some(lp);
        }

        // Reverb zones act on everything while the listener is inside them (full within minDistance, fading out
        // to maxDistance).
        let (mut wet, mut room, mut damping) = (0.0f32, None, None);
        for (c, z) in scene.iter::<AudioReverbZone>() {
            let Some(e) = scene.component(c).filter(|e| e.enabled && scene.active_in_hierarchy(e.owner)) else {
                continue;
            };
            let d = (scene.position(e.owner) - lp).length();
            let k = if d <= z.min_distance {
                1.0
            } else if d >= z.max_distance {
                0.0
            } else {
                1.0 - (d - z.min_distance) / (z.max_distance - z.min_distance).max(1e-3)
            };
            if k * z.wet > wet {
                wet = k * z.wet;
                room = Some(z.room_size);
                damping = Some(z.damping);
            }
        }
        if let Some(out) = &mut self.output {
            let zone = [wet, room.unwrap_or(out.zone[1]), damping.unwrap_or(out.zone[2])];
            if zone != out.zone {
                out.zone = zone;
                out.send(Command::Zone { wet: zone[0], room_size: zone[1], damping: zone[2] });
            }
        }

        // Snapshot transition.
        if let Some(mut t) = self.transition.take() {
            t.elapsed += dt;
            let k = if t.time > 0.0 { (t.elapsed / t.time).min(1.0) } else { 1.0 };
            for (key, target) in &t.to {
                let start = t.from.get(key).copied().unwrap_or(*target);
                self.apply_mixer_value(key, start + (target - start) * k);
            }
            if k < 1.0 {
                self.transition = Some(t);
            }
        }

        // Sources: pre-normalize listener basis once per frame; compute `rel` and `distance` once per voice;
        // reuse scratch buffers and cached `custom_rolloff` keypoints.
        let basis = ListenerBasis::from_listener(&self.listener);
        let source_stamp = (scene.uid(), scene.component_type_version::<AudioSource>());
        let inv_dt = 1.0 / dt;
        let min_ch_gain = self.config.min_channel_gain;
        let sos = self.config.speed_of_sound;
        self.finished_scratch.clear();
        self.ranks_scratch.clear();
        for (&id, state) in &mut self.voices {
            let (Some(src), Some(owner)) = (scene.get_as::<AudioSource>(id), scene.component_owner(id)) else {
                self.finished_scratch.push(id);
                continue;
            };
            let v = &mut state.params;
            let mut gain = if src.mute { 0.0 } else { src.volume };
            let mut audibility = gain;
            if src.spatial_blend > 0.01 {
                let p = scene.position(owner);
                let velocity = state.last_pos.map_or(Vec3::ZERO, |last| (p - last) * inv_dt);
                state.last_pos = Some(p);
                let rel = p - basis.pos;
                let dist = rel.length();
                (v.pan, v.doppler) = spatialize_basis(&basis, rel, dist, velocity, src, min_ch_gain, sos);
                if src.rolloff_mode == 2 {
                    if state.rolloff_stamp != source_stamp {
                        parse_custom_rolloff(&src.custom_rolloff, &mut state.rolloff_keys);
                        state.rolloff_stamp = source_stamp;
                    }
                    let k =
                        eval_custom_rolloff(&state.rolloff_keys, (dist / src.max_distance.max(1e-3)).clamp(0.0, 1.0));
                    gain *= k;
                    audibility *= k;
                } else if src.rolloff_mode == 1 {
                    let norm = (dist - src.min_distance) / (src.max_distance - src.min_distance).max(1e-3);
                    audibility *= 1.0 - norm.clamp(0.0, 1.0);
                } else {
                    audibility *= src.min_distance / dist.max(src.min_distance);
                }
            } else {
                v.pan = [1.0, 1.0];
                v.doppler = 1.0;
            }
            v.pitch = src.pitch;
            v.paused = state.paused || (self.listener_paused && !src.ignore_listener_pause);
            state.gain = gain;
            state.audibility = audibility;
            let group_volume =
                if src.group.is_empty() { 1.0 } else { self.group_volumes.get(&src.group).copied().unwrap_or(1.0) };
            self.ranks_scratch.push((id, src.priority, audibility * group_volume));
            if !state.playing.load(Ordering::Relaxed) && !src.looping {
                self.finished_scratch.push(id);
            }
        }
        let finished_len = self.finished_scratch.len();
        for idx in 0..finished_len {
            let id = self.finished_scratch[idx];
            self.stop(id);
        }

        // Voice limit: lower priority value wins, then the louder voice; the rest keep playing silently.
        self.ranks_scratch.sort_by(|a, b| a.1.cmp(&b.1).then(b.2.total_cmp(&a.2)));
        for (i, &(id, _, _)) in self.ranks_scratch.iter().enumerate() {
            if let Some(state) = self.voices.get_mut(&id) {
                state.virtualized = i >= self.max_real_voices;
            }
        }

        // Parameters that changed go to the callback (dropped ones are sent again next frame).
        let Some(out) = &mut self.output else { return };
        for state in self.voices.values_mut() {
            state.params.volume = if state.virtualized { 0.0 } else { state.gain };
            if state.sent != Some(state.params) && out.try_send(Command::Voice(state.slot, state.params)) {
                state.sent = Some(state.params);
            }
        }

        // Update and retire overlapping one-shot voices.
        let mut i = 0;
        while i < self.one_shots.len() {
            if !self.one_shots[i].playing.load(Ordering::Relaxed) {
                let os = self.one_shots.swap_remove(i);
                out.send(Command::Stop(os.slot));
                out.free_slots.push(os.slot);
                continue;
            }
            let os = &mut self.one_shots[i];
            if let Some(cid) = os.owner_comp {
                if let (Some(src), Some(owner)) = (scene.get_as::<AudioSource>(cid), scene.component_owner(cid)) {
                    let mut gain = if src.mute { 0.0 } else { src.volume * os.volume_scale };
                    if src.spatial_blend > 0.01 {
                        let p = scene.position(owner);
                        let rel = p - basis.pos;
                        let dist = rel.length();
                        (os.params.pan, os.params.doppler) =
                            spatialize_basis(&basis, rel, dist, Vec3::ZERO, src, min_ch_gain, sos);
                        if src.rolloff_mode == 2 {
                            if os.rolloff_stamp != source_stamp {
                                parse_custom_rolloff(&src.custom_rolloff, &mut os.rolloff_keys);
                                os.rolloff_stamp = source_stamp;
                            }
                            gain *= eval_custom_rolloff(
                                &os.rolloff_keys,
                                (dist / src.max_distance.max(1e-3)).clamp(0.0, 1.0),
                            );
                        }
                    } else {
                        os.params.pan = [1.0, 1.0];
                        os.params.doppler = 1.0;
                    }
                    os.params.volume = gain;
                    os.params.pitch = src.pitch;
                    os.params.paused = self.listener_paused && !src.ignore_listener_pause;
                } else {
                    os.params.paused = self.listener_paused && !os.ignore_listener_pause;
                }
            } else if let Some(pos) = os.fixed_pos {
                let dummy = AudioSource {
                    spatial_blend: os.spatial_blend,
                    min_distance: os.min_distance,
                    max_distance: os.max_distance,
                    rolloff_mode: os.rolloff_mode,
                    ..Default::default()
                };
                let rel = pos - basis.pos;
                let dist = rel.length();
                (os.params.pan, os.params.doppler) =
                    spatialize_basis(&basis, rel, dist, Vec3::ZERO, &dummy, min_ch_gain, sos);
                os.params.paused = self.listener_paused && !os.ignore_listener_pause;
            }
            if os.sent != Some(os.params) && out.try_send(Command::Voice(os.slot, os.params)) {
                os.sent = Some(os.params);
            }
            i += 1;
        }
    }
}

impl Drop for AudioSystem {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rolloff_curves() {
        assert_eq!(attenuation(0, 2.0, 1.0, 50.0), 0.5);
        assert_eq!(attenuation(0, 0.5, 1.0, 50.0), 1.0);
        assert!((attenuation(1, 25.5, 1.0, 50.0) - 0.5).abs() < 1e-6);
        let curve = json!([[0.0, 1.0], [0.5, 0.0]]);
        assert_eq!(custom_rolloff(&curve, 0.0), 1.0);
        assert!((custom_rolloff(&curve, 0.2) - 0.6).abs() < 1e-6);
        assert_eq!(custom_rolloff(&curve, 0.6), 0.0);
        assert!((custom_rolloff(&Json::Null, 0.25) - 0.75).abs() < 1e-6);
    }

    #[test]
    fn panning_and_doppler() {
        let l = Listener { pos: Vec3::ZERO, forward: Vec3::FORWARD, up: Vec3::UP, velocity: Vec3::ZERO };
        let src = AudioSource::default();
        let (front, _) = spatialize(&l, Vec3::new(0.0, 0.0, 1.0), Vec3::ZERO, &src);
        assert_eq!(front, [1.0, 1.0]);
        let (right, _) = spatialize(&l, Vec3::new(1.0, 0.0, 0.0), Vec3::ZERO, &src);
        assert!(right[1] == 1.0 && right[0] < 0.5);
        // Approaching sources sound higher, receding ones lower.
        let rel = Vec3::new(0.0, 0.0, 10.0);
        assert!(doppler_pitch(rel, Vec3::new(0.0, 0.0, -20.0), Vec3::ZERO, 1.0) > 1.0);
        assert!(doppler_pitch(rel, Vec3::new(0.0, 0.0, 20.0), Vec3::ZERO, 1.0) < 1.0);
        assert!(doppler_pitch(rel, Vec3::ZERO, Vec3::new(0.0, 0.0, 20.0), 1.0) > 1.0);
    }

    /// 16-bit PCM WAV with a sine tone.
    fn write_tone(p: &Path, seconds: f32, channels: u16) {
        const SR: u32 = 44100;
        let frames = (seconds * SR as f32) as usize;
        let s: Vec<i16> = (0..frames * channels as usize)
            .map(|i| {
                ((std::f32::consts::TAU * 440.0 * (i / channels as usize) as f32 / SR as f32).sin() * 16000.0) as i16
            })
            .collect();
        let data = (s.len() * 2) as u32;
        let mut b: Vec<u8> = Vec::new();
        b.extend(b"RIFF");
        b.extend((36 + data).to_le_bytes());
        b.extend(b"WAVEfmt ");
        b.extend(16u32.to_le_bytes());
        b.extend(1u16.to_le_bytes());
        b.extend(channels.to_le_bytes());
        b.extend(SR.to_le_bytes());
        b.extend((SR * channels as u32 * 2).to_le_bytes());
        b.extend((channels * 2).to_le_bytes());
        b.extend(16u16.to_le_bytes());
        b.extend(b"data");
        b.extend(data.to_le_bytes());
        s.iter().for_each(|x| b.extend(x.to_le_bytes()));
        std::fs::write(p, b).unwrap();
    }

    /// The callback path (commands of every kind, all load types, looping streams, voice table growth, graph
    /// replacement, effect reconfiguration) neither allocates nor frees: the counting allocator of `rt_check` is armed
    /// inside `Renderer::process`.
    #[test]
    fn callback_path_does_not_allocate() {
        use crate::assets::set_audio_import_settings;
        use crate::mixer::{AudioEffect, AudioMixerGroup, AudioSnapshot};
        use zengine_scene::components::register_builtin_components;

        register_builtin_components();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("Assets")).unwrap();
        let mut db = AssetDatabase::new();
        db.set_project_root(root);
        for (name, channels) in [("pcm", 1), ("mem", 2), ("disk", 2)] {
            write_tone(&root.join(format!("Assets/{name}.wav")), 0.2, channels);
        }
        db.refresh();
        for (name, t) in [("mem", LoadType::CompressedInMemory), ("disk", LoadType::Streaming)] {
            let s = AudioImportSettings {
                load_type: t,
                force_to_mono: false,
                load_in_background: false,
                ..Default::default()
            };
            assert!(set_audio_import_settings(&mut db, &format!("Assets/{name}.wav"), &s));
        }

        let mut mixer = AudioMixerAsset::default();
        mixer.groups.push(AudioMixerGroup::new("Master", ""));
        let mut sfx = AudioMixerGroup::new("SFX", "Master");
        sfx.effects.extend(AudioMixerAsset::EFFECT_TYPES.iter().map(|t| AudioEffect {
            effect_type: (*t).into(),
            params: AudioMixerAsset::default_params(t),
            bypass: false,
        }));
        mixer.groups.push(sfx);
        mixer.snapshots.push(AudioSnapshot { name: "Quiet".into(), values: [("SFX.volume".into(), -20.0)].into() });

        let mut scene = Scene::new();
        let listener = scene.create("Listener", None);
        scene.add(listener, AudioListener).unwrap();
        let mut sources = Vec::new();
        for (i, clip) in ["pcm", "mem", "disk"].iter().cycle().take(80).enumerate() {
            let go = scene.create("Source", None);
            scene.set_position(go, Vec3::new(i as f32, 0.0, 2.0));
            let src = AudioSource {
                clip: db.ref_from_path(&format!("Assets/{clip}.wav")),
                looping: true,
                group: if i % 2 == 0 { "SFX".into() } else { String::new() },
                spatial_blend: if i % 3 == 0 { 1.0 } else { 0.0 },
                rolloff_mode: (i % 3) as i32,
                ..Default::default()
            };
            sources.push(scene.add(go, src).unwrap());
        }
        let zone = scene.create("Zone", None);
        scene.add(zone, AudioReverbZone { wet: 0.5, ..Default::default() }).unwrap();

        let mut audio = AudioSystem::new();
        audio.set_headless(true);
        audio.set_mixer(&mixer);
        assert!(audio.ensure_started());
        let before = crate::rt_check::violations();
        let mut buf = vec![0.0f32; 4800 * 2];
        let mut energy = 0.0f32;
        let mut render = |audio: &mut AudioSystem, scene: &Scene| {
            audio.update(scene);
            assert_eq!(audio.read_frames(&mut buf), 4800);
            energy += buf.iter().map(|x| x * x).sum::<f32>();
        };

        // More voices than the initial table: it grows while playing.
        for &s in &sources {
            assert!(audio.play(&scene, &db, s));
        }
        // 0.2 s clips: the streams loop several times (by seeking on the feeding side).
        for _ in 0..10 {
            render(&mut audio, &scene);
        }
        assert!(sources.iter().all(|&s| audio.is_playing(s)));
        // Parameter changes: filter order and cutoff (sections change), echo, master, group, snapshot fade.
        assert!(audio.set_mixer_value("SFX.0.order", 5.0) && audio.set_mixer_value("SFX.0.cutoff", 800.0));
        assert!(audio.set_mixer_value("SFX.2.decay", 0.7));
        audio.set_master_volume(0.5);
        audio.set_group_volume("SFX", 0.3);
        assert!(audio.transition_to_snapshot("Quiet", 0.05));
        audio.set_max_real_voices(8);
        for _ in 0..4 {
            render(&mut audio, &scene);
        }
        // Stops (voices go back to the main thread), restarts in reused slots, a new graph, the end of play.
        for &s in sources.iter().step_by(2) {
            audio.stop(s);
        }
        render(&mut audio, &scene);
        for &s in sources.iter().step_by(4) {
            assert!(audio.play(&scene, &db, s));
        }
        render(&mut audio, &scene);
        audio.set_mixer(&mixer);
        for &s in &sources[..6] {
            assert!(audio.play(&scene, &db, s));
        }
        render(&mut audio, &scene);
        audio.set_muted(true);
        audio.end_play();
        render(&mut audio, &scene);

        assert!(energy > 1.0, "the scenario produced sound");
        assert_eq!(crate::rt_check::violations(), before, "allocations or frees on the callback path");
    }

    #[test]
    fn one_shot_pause_seek_and_listener_pause() {
        zengine_scene::components::register_builtin_components();
        let dir = tempfile::tempdir().unwrap();
        let audio_dir = dir.path().join("Assets/Audio");
        std::fs::create_dir_all(&audio_dir).unwrap();
        let clip_path = audio_dir.join("beep.wav");
        write_tone(&clip_path, 1.0, 1);
        let mut db = AssetDatabase::new();
        db.set_project_root(dir.path());
        db.refresh();
        let clip_ref = db.ref_from_path("Assets/Audio/beep.wav");

        let mut scene = Scene::new();
        let go = scene.create("Speaker", None);
        let src = scene.add_component(go, "AudioSource").unwrap();
        {
            let s = scene.get_as_mut::<AudioSource>(src).unwrap();
            s.clip = clip_ref.clone();
            s.play_on_awake = false;
            s.looping = true;
        }
        let ui_go = scene.create("UiSpeaker", None);
        let ui_src = scene.add_component(ui_go, "AudioSource").unwrap();
        {
            let s = scene.get_as_mut::<AudioSource>(ui_src).unwrap();
            s.clip = clip_ref.clone();
            s.play_on_awake = false;
            s.ignore_listener_pause = true;
            s.looping = true;
        }

        let mut audio = AudioSystem::new();
        audio.set_headless(true);
        assert!(audio.ensure_started());

        // Play, advance, check playback_time, pause & verify silence/frozen time, seek, unpause.
        assert!(audio.play(&scene, &db, src));
        let mut buf = vec![0.0f32; 4800 * 2];
        audio.update(&scene);
        audio.read_frames(&mut buf);
        let t1 = audio.playback_time(src);
        assert!(t1 > 0.05 && t1 < 0.25, "t1={t1}");

        audio.pause(src);
        assert!(!audio.is_playing(src));
        audio.update(&scene);
        audio.read_frames(&mut buf);
        let energy_paused: f32 = buf.iter().map(|x| x * x).sum();
        assert!(energy_paused < 1e-6, "paused voice must be silent, energy={energy_paused}");
        let t2 = audio.playback_time(src);
        assert!((t2 - t1).abs() < 1e-3, "time froze while paused: {t1} vs {t2}");

        audio.set_playback_time(src, 0.5);
        audio.unpause(src);
        audio.update(&scene);
        audio.read_frames(&mut buf);
        let t3 = audio.playback_time(src);
        assert!(t3 >= 0.5, "seeked time={t3}");

        // Global listener pause silences normal source, but ui_src with ignore_listener_pause keeps playing.
        assert!(audio.play(&scene, &db, ui_src));
        audio.set_listener_pause(true);
        assert!(audio.listener_pause());
        audio.update(&scene);
        audio.read_frames(&mut buf);
        let energy_ui: f32 = buf.iter().map(|x| x * x).sum();
        assert!(energy_ui > 0.1, "ignore_listener_pause source must keep playing");

        // PlayOneShot & PlayClipAtPoint produce audio even without looping voice.
        audio.stop(src);
        audio.stop(ui_src);
        audio.set_listener_pause(false);
        assert!(audio.play_one_shot(&scene, &db, src, &clip_ref, 0.8));
        assert!(audio.play_clip_at_point(&db, &clip_ref, Vec3::ZERO, 0.5));
        audio.update(&scene);
        audio.read_frames(&mut buf);
        let energy_oneshot: f32 = buf.iter().map(|x| x * x).sum();
        assert!(energy_oneshot > 0.1, "one-shot clips must produce sound");
    }

    #[test]
    fn live_stream_spatializes_and_callback_does_not_allocate() {
        zengine_scene::components::register_builtin_components();
        let mut scene = Scene::new();
        let listener_go = scene.create("Listener", None);
        scene.add_component(listener_go, "AudioListener").unwrap();
        let speaker_go = scene.create("Speaker", None);
        // Place speaker to the right (+X) so the right ear receives higher energy than the left ear.
        scene.set_position(speaker_go, Vec3::new(4.0, 0.0, 0.0));
        let src_id = scene.add_component(speaker_go, "AudioSource").unwrap();
        {
            let s = scene.get_as_mut::<AudioSource>(src_id).unwrap();
            s.spatial_blend = 1.0;
            s.min_distance = 1.0;
            s.max_distance = 30.0;
        }

        let mut audio = AudioSystem::new();
        audio.set_headless(true);
        assert!(audio.start_stream(&scene, src_id, 24_000, 1));
        assert!(audio.is_stream_active(src_id));

        let tone: Vec<f32> =
            (0..2400).map(|i| (std::f32::consts::TAU * 440.0 * i as f32 / 24_000.0).sin() * 0.5).collect();
        assert_eq!(audio.push_stream_samples(src_id, &tone), tone.len());
        assert!(audio.stream_buffered_frames(src_id).unwrap_or(0) >= 2400);

        audio.update(&scene);
        let mut buf = vec![0.0f32; 4096 * 2];
        let before = crate::rt_check::violations();
        {
            let _guard = crate::rt_check::forbid();
            if let Some(o) = &mut audio.output
                && let Some(r) = &mut o.renderer
            {
                r.process(&mut buf);
            }
        }
        assert_eq!(crate::rt_check::violations(), before, "LiveReader callback must not allocate");

        let left_e: f32 = buf.as_chunks::<2>().0.iter().map(|f| f[0] * f[0]).sum();
        let right_e: f32 = buf.as_chunks::<2>().0.iter().map(|f| f[1] * f[1]).sum();
        assert!(right_e > 1.0, "right channel should carry voice audio, energy={right_e}");
        assert!(right_e > left_e * 2.0, "3D panning expected right > 2*left: L={left_e}, R={right_e}");

        // Draining without stopping keeps stream alive and decays to silence (no stop on underrun).
        let mut silence = vec![0.0f32; 4096 * 2];
        audio.read_frames(&mut silence);
        audio.read_frames(&mut silence);
        assert!(audio.is_stream_active(src_id));
        assert!(audio.is_playing(src_id));
        let tail_e: f32 = silence.iter().map(|x| x * x).sum();
        assert!(tail_e < 1e-4, "underrun should decay to silence, tail_e={tail_e}");

        audio.stop_stream(src_id);
        assert!(!audio.is_stream_active(src_id));
        assert!(!audio.is_playing(src_id));
    }

    #[test]
    fn headless_microphone_capture_and_resampler() {
        let mut audio = AudioSystem::new();
        audio.set_headless(true);
        assert!(!audio.mic_devices().is_empty());
        assert_eq!(audio.mic_start(None, 24_000).unwrap(), 24_000);
        assert!(audio.mic_is_recording());
        assert_eq!(audio.mic_sample_rate(), 24_000);

        let input = [0.25f32, -0.5, 0.75, 0.125];
        assert_eq!(audio.mic_inject(&input), input.len());
        let mut out = [0.0f32; 8];
        let got = audio.mic_read(&mut out);
        assert_eq!(got, input.len());
        assert_eq!(&out[..got], &input);

        audio.mic_stop();
        assert!(!audio.mic_is_recording());

        // Verify linear downsampler (48 kHz stereo -> 24 kHz mono).
        let (mut tx, mut rx) = crate::ring::ring::<f32>(1024);
        let mut rs = crate::capture::MonoResampler::new(48_000, 24_000);
        let stereo_48k: Vec<f32> = (0..480)
            .flat_map(|i| {
                let v = (i as f32) / 480.0;
                [v, v]
            })
            .collect();
        rs.push_interleaved(&stereo_48k, 2, &mut tx);
        let mut mono_24k = [0.0f32; 512];
        let n = rx.pop_slice(&mut mono_24k);
        assert!((238..=242).contains(&n), "expected ~240 frames after 2:1 downsample, got {n}");
    }
}
