//! The audio runtime: 2D/3D sources, mixer groups with effects and snapshots, reverb zones, rolloff curves,
//! Doppler and voice priorities (FR-AUD-01, FR-AUD-02). Port of `AudioSystem` (Audio.cpp).
//!
//! The C++ engine ran a miniaudio node graph on the device thread. Here the [`Graph`] is shared with a cpal output
//! callback behind a mutex; this side owns the bookkeeping (clip caches, listener, voice priorities, snapshot
//! transitions) and sets parameters on the graph. 3D attenuation, panning and Doppler are computed here from the
//! listener and source positions (miniaudio's spatializer rules) and handed to the graph as per-channel gains and a
//! pitch factor. Headless mode has no device: [`AudioSystem::read_frames`] pulls the output (tests).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use zengine_assets::AssetDatabase;
use zengine_core::{Json, ObjectId, files, log_warn};
use zengine_math::Vec3;
use zengine_scene::Scene;
use zengine_scene::components::{AudioListener, AudioReverbZone, AudioSource, Camera};

use crate::assets::audio_import_settings;
use crate::decode::{Origin, Pcm, StreamDecoder, decode_file};
use crate::graph::{Graph, Source, Voice};
use crate::mixer::{AudioImportSettings, AudioMixerAsset, LoadType, atoi, db_to_linear};

/// Output rate of the headless graph (and its channel count is always 2).
const HEADLESS_RATE: u32 = 48000;
/// miniaudio's speed of sound for Doppler.
const SPEED_OF_SOUND: f32 = 343.3;
/// Panning floor: a channel facing away from the sound keeps at least this gain (miniaudio's default).
const MIN_CHANNEL_GAIN: f32 = 0.2;

struct Output {
    graph: Arc<Mutex<Graph>>,
    /// The device stream (None when headless). Dropped first on shutdown: it stops the callback.
    stream: Option<cpal::Stream>,
}

/// Main-thread state of a playing voice.
struct VoiceState {
    last_pos: Option<Vec3>,
    virtualized: bool,
    audibility: f32,
}

#[derive(Clone, Copy)]
struct Listener {
    pos: Vec3,
    forward: Vec3,
    up: Vec3,
    velocity: Vec3,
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
    headless: bool,
    master: f32,
    muted: bool,
    max_real_voices: usize,
    /// Runtime multipliers per group (linear).
    group_volumes: HashMap<String, f32>,
    mixer: AudioMixerAsset,

    /// Decoded PCM shared between voices playing the same clip (`"<file>"` or `"<file>`|mono").
    pcm_cache: HashMap<String, Arc<Pcm>>,
    /// Import settings per clip path (read from the .meta once; dropped when the asset database changes).
    import_cache: HashMap<String, AudioImportSettings>,
    import_version: u64,
    /// File bytes of compressed-in-memory clips.
    file_cache: HashMap<String, Arc<[u8]>>,

    voices: BTreeMap<ObjectId, VoiceState>,
    listener: Listener,
    last_listener: Option<Vec3>,
    last_update: Instant,
    transition: Option<Transition>,
}

impl Default for AudioSystem {
    fn default() -> Self {
        Self::new()
    }
}

fn lock(graph: &Mutex<Graph>) -> MutexGuard<'_, Graph> {
    graph.lock().unwrap_or_else(PoisonError::into_inner)
}

fn pcm_key(file: &Path, mono: bool) -> String {
    format!("{}{}", file.to_string_lossy(), if mono { "|mono" } else { "" })
}

// ---------------------------------------------------------------- device

fn build_stream<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    graph: Arc<Mutex<Graph>>,
) -> Result<cpal::Stream, cpal::Error> {
    let channels = (config.channels as usize).max(1);
    let mut scratch: Vec<f32> = Vec::new();
    device.build_output_stream(
        config,
        move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
            let frames = data.len() / channels;
            scratch.resize(frames * 2, 0.0);
            lock(&graph).render(&mut scratch);
            for (out, s) in data.chunks_mut(channels).zip(scratch.as_chunks::<2>().0) {
                if channels == 1 {
                    out[0] = T::from_sample((s[0] + s[1]) * 0.5);
                } else {
                    out[0] = T::from_sample(s[0]);
                    out[1] = T::from_sample(s[1]);
                    out[2..].iter_mut().for_each(|x| *x = T::from_sample(0.0f32));
                }
            }
        },
        |e: cpal::Error| log_warn!("Audio output error: {e}"),
        None,
    )
}

/// Opens the default output device; the graph runs at its rate.
fn open_device() -> Option<Output> {
    let device = cpal::default_host().default_output_device()?;
    let config = device.default_output_config().ok()?;
    let format = config.sample_format();
    let config: cpal::StreamConfig = config.into();
    let graph = Arc::new(Mutex::new(Graph::new(config.sample_rate)));
    let g = graph.clone();
    let stream = match format {
        SampleFormat::F32 => build_stream::<f32>(&device, config, g),
        SampleFormat::I16 => build_stream::<i16>(&device, config, g),
        SampleFormat::U16 => build_stream::<u16>(&device, config, g),
        SampleFormat::I32 => build_stream::<i32>(&device, config, g),
        SampleFormat::F64 => build_stream::<f64>(&device, config, g),
        _ => return None,
    }
    .ok()?;
    stream.play().ok()?;
    Some(Output { graph, stream: Some(stream) })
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

/// Per-channel gains (attenuation and panning) and the Doppler pitch of a 3D source.
fn spatialize(l: &Listener, pos: Vec3, velocity: Vec3, src: &AudioSource) -> ([f32; 2], f32) {
    let rel = pos - l.pos;
    let distance = rel.length();
    // Custom rolloff: the curve is applied as the voice volume (C++: a linear model that never attenuates).
    let atten = if src.rolloff_mode == 2 {
        1.0
    } else {
        attenuation(src.rolloff_mode, distance, src.min_distance, src.max_distance)
    };
    // Listener space: x right, y up, z forward. Speakers at +-45 degrees in front.
    let forward = l.forward.normalize();
    let up = l.up.normalize();
    let right = up.cross(forward).normalize();
    let unit = if distance > 0.0 { rel * (1.0 / distance) } else { Vec3::ZERO };
    let local = Vec3::new(unit.dot(right), unit.dot(up), unit.dot(forward));
    let h = std::f32::consts::FRAC_1_SQRT_2;
    // Gain is reduced only on the side opposite the speaker (miniaudio's panning), never below the floor.
    let pan = [Vec3::new(-h, 0.0, h), Vec3::new(h, 0.0, h)].map(|dir| {
        let d = local.dot(dir);
        atten * if d >= 0.0 { 1.0 } else { (1.0 + d).max(MIN_CHANNEL_GAIN) }
    });
    (pan, doppler_pitch(rel, velocity, l.velocity, src.doppler_level.max(0.0)))
}

/// `ma_doppler_pitch`: velocities projected on the source-to-listener axis.
fn doppler_pitch(rel: Vec3, source_vel: Vec3, listener_vel: Vec3, factor: f32) -> f32 {
    let len = rel.length();
    if len <= 0.0 || factor <= 0.0 {
        return 1.0;
    }
    let axis = rel * (-1.0 / len);
    let limit = SPEED_OF_SOUND / factor;
    let vls = axis.dot(listener_vel).min(limit);
    let vss = axis.dot(source_vel).min(limit);
    let den = (SPEED_OF_SOUND - factor * vss).max(1e-3);
    ((SPEED_OF_SOUND - factor * vls) / den).max(0.0)
}

/// Custom rolloff: (normalized distance, gain) points, linear in between.
fn custom_rolloff(curve: &Json, d: f32) -> f32 {
    let Some(keys) = curve.as_array().filter(|a| !a.is_empty()) else { return 1.0 - d.clamp(0.0, 1.0) };
    let (mut pd, mut pg) = (0.0f32, 1.0f32);
    let mut first = true;
    for k in keys {
        let Some(k) = k.as_array().filter(|k| k.len() >= 2) else { continue };
        let kd = k[0].as_f64().unwrap_or(0.0) as f32;
        let kg = k[1].as_f64().unwrap_or(0.0) as f32;
        if first && d <= kd {
            return kg;
        }
        if !first && d <= kd {
            return pg + (kg - pg) * ((d - pd) / (kd - pd).max(1e-6));
        }
        pd = kd;
        pg = kg;
        first = false;
    }
    pg
}

impl AudioSystem {
    pub fn new() -> Self {
        Self {
            output: None,
            failed: false,
            headless: false,
            master: 1.0,
            muted: false,
            max_real_voices: 32,
            group_volumes: HashMap::new(),
            mixer: AudioMixerAsset::default(),
            pcm_cache: HashMap::new(),
            import_cache: HashMap::new(),
            import_version: u64::MAX,
            file_cache: HashMap::new(),
            voices: BTreeMap::new(),
            listener: Listener { pos: Vec3::ZERO, forward: Vec3::FORWARD, up: Vec3::UP, velocity: Vec3::ZERO },
            last_listener: None,
            last_update: Instant::now(),
            transition: None,
        }
    }

    /// Without an output device the graph still runs; [`read_frames`](Self::read_frames) pulls interleaved stereo
    /// samples (tests). Takes effect at the next start.
    pub fn set_headless(&mut self, headless: bool) {
        self.headless = headless;
    }

    fn graph(&self) -> Option<MutexGuard<'_, Graph>> {
        self.output.as_ref().map(|o| lock(&o.graph))
    }

    /// Starts the audio engine (lazily, on first play). False when no device is available (logged once; sound
    /// stays off).
    pub fn ensure_started(&mut self) -> bool {
        if self.output.is_some() {
            return true;
        }
        if self.failed {
            return false;
        }
        let output = if self.headless {
            Some(Output { graph: Arc::new(Mutex::new(Graph::new(HEADLESS_RATE))), stream: None })
        } else {
            open_device()
        };
        let Some(output) = output else {
            log_warn!("Audio device unavailable; sound is disabled");
            self.failed = true;
            return false;
        };
        lock(&output.graph).volume = if self.muted { 0.0 } else { self.master };
        self.output = Some(output);
        self.rebuild_graph();
        true
    }

    pub fn shutdown(&mut self) {
        let Some(mut output) = self.output.take() else { return };
        // Stop the device first: its callback mixes through the voices and effects dropped below.
        output.stream = None;
        let mut g = lock(&output.graph);
        g.voices.clear();
        g.groups.clear();
        drop(g);
        self.voices.clear();
        self.transition = None;
    }

    /// Output rate (0 before the engine started).
    pub fn sample_rate(&self) -> u32 {
        self.graph().map_or(0, |g| g.sample_rate)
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

    fn apply_master(&self) {
        let v = if self.muted { 0.0 } else { self.master };
        if let Some(mut g) = self.graph() {
            g.volume = v;
        }
    }

    /// Runtime multiplier of a mixer group (linear, default 1), on top of the mixer's own volume.
    pub fn set_group_volume(&mut self, group: &str, v: f32) {
        let v = v.max(0.0);
        self.group_volumes.insert(group.to_owned(), v);
        if let Some(mut g) = self.graph()
            && let Some(i) = g.find_group(group)
        {
            let grp = &mut g.groups[i];
            grp.gain = db_to_linear(grp.volume_db) * v;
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
        let Some(mut g) = self.graph() else { return 0 };
        let frames = out.len() / 2;
        g.render(&mut out[..frames * 2]);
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

    /// New groups and effects from the mixer (voices stop: they were attached to the old groups).
    fn rebuild_graph(&mut self) {
        if let Some(mut g) = self.graph() {
            g.build(&self.mixer);
            for grp in &mut g.groups {
                grp.gain = db_to_linear(grp.volume_db) * self.group_volume(&grp.name);
            }
        }
        self.voices.clear();
        self.transition = None;
    }

    fn resolve_key<'a>(&'a self, key_or_exposed: &'a str) -> &'a str {
        self.mixer.exposed.get(key_or_exposed).map_or(key_or_exposed, String::as_str)
    }

    fn apply_mixer_value(&mut self, key: &str, value: f32) {
        self.mixer.set(key, value);
        let Some((group, rest)) = key.split_once('.') else { return };
        let runtime = self.group_volume(group);
        let mixer = &self.mixer;
        let Some(output) = &self.output else { return };
        let mut g = lock(&output.graph);
        let sample_rate = g.sample_rate;
        let Some(gi) = g.find_group(group) else { return };
        let grp = &mut g.groups[gi];
        if rest == "volume" {
            grp.volume_db = value;
            grp.gain = db_to_linear(value) * runtime;
            return;
        }
        let Some((idx, _)) = rest.split_once('.') else { return };
        // The effect index counts the asset's effects; the runtime chain only has the non-bypassed ones.
        let Some(asset) = mixer.find(group) else { return };
        let asset_idx = atoi(idx);
        let Some(fx) = asset.effects.get(asset_idx).filter(|fx| !fx.bypass) else { return };
        let runtime_idx = asset.effects[..asset_idx].iter().filter(|e| !e.bypass).count();
        if let Some(e) = grp.effects.get_mut(runtime_idx) {
            e.configure(&fx.params, sample_rate);
        }
    }

    /// Sets a mixer value by key ("SFX.volume", "SFX.0.cutoff") or exposed name; false for unknown keys.
    pub fn set_mixer_value(&mut self, key_or_exposed: &str, value: f32) -> bool {
        let key = self.resolve_key(key_or_exposed).to_owned();
        if !self.mixer.values().contains_key(&key) {
            return false;
        }
        self.apply_mixer_value(&key, value);
        true
    }

    pub fn get_mixer_value(&self, key_or_exposed: &str) -> Option<f32> {
        self.mixer.values().get(self.resolve_key(key_or_exposed)).copied()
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
        let ids: Vec<ObjectId> = scene.view::<AudioSource>().to_vec();
        for id in ids {
            let (Some(entry), Some(src)) = (scene.component(id), scene.get_as::<AudioSource>(id)) else { continue };
            if src.play_on_awake && entry.enabled && scene.active_in_hierarchy(entry.owner) && !src.clip.is_empty() {
                self.play(scene, db, id);
            }
        }
    }

    /// Stops everything.
    pub fn end_play(&mut self) {
        if let Some(mut g) = self.graph() {
            g.voices.clear();
            g.zone_reverb.wet = 0.0;
        }
        self.voices.clear();
        self.last_listener = None;
    }

    /// Decodes the decompress-on-load clips of the scene's audio sources on worker threads (scene loading) instead
    /// of at their first play (a hitch on the main thread).
    pub fn prefetch(&mut self, scene: &Scene, db: &AssetDatabase) {
        let mut jobs: Vec<(PathBuf, bool, String)> = Vec::new();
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
            if import.load_type != LoadType::DecompressOnLoad {
                continue;
            }
            let file = db.absolute_path(&rel);
            let key = pcm_key(&file, import.force_to_mono);
            if self.pcm_cache.contains_key(&key) || !seen.insert(key.clone()) {
                continue;
            }
            jobs.push((file, import.force_to_mono, key));
        }
        if jobs.is_empty() {
            return;
        }
        let next = AtomicUsize::new(0);
        let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).min(jobs.len());
        let results: Vec<(usize, Option<Pcm>)> = std::thread::scope(|s| {
            let handles: Vec<_> = (0..workers)
                .map(|_| {
                    s.spawn(|| {
                        let mut out = Vec::new();
                        loop {
                            let i = next.fetch_add(1, Ordering::Relaxed);
                            let Some((file, mono, _)) = jobs.get(i) else { break };
                            out.push((i, decode_file(file, *mono)));
                        }
                        out
                    })
                })
                .collect();
            handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
        });
        for (i, pcm) in results {
            if let Some(pcm) = pcm {
                self.pcm_cache.insert(jobs[i].2.clone(), Arc::new(pcm));
            }
        }
    }

    fn decode(&mut self, file: &Path, mono: bool) -> Option<Arc<Pcm>> {
        let key = pcm_key(file, mono);
        if let Some(p) = self.pcm_cache.get(&key) {
            return Some(p.clone());
        }
        let pcm = Arc::new(decode_file(file, mono)?);
        self.pcm_cache.insert(key, pcm.clone());
        Some(pcm)
    }

    fn open_source(&mut self, file: &Path, import: &AudioImportSettings) -> Option<Source> {
        let mono = import.force_to_mono;
        match import.load_type {
            LoadType::DecompressOnLoad => Some(Source::Pcm { pcm: self.decode(file, mono)?, pos: 0 }),
            LoadType::CompressedInMemory => {
                let key = file.to_string_lossy().into_owned();
                let bytes = match self.file_cache.get(&key) {
                    Some(b) => b.clone(),
                    None => {
                        let b: Arc<[u8]> = files::read_binary_file(file).ok()?.into();
                        self.file_cache.insert(key, b.clone());
                        b
                    }
                };
                let ext = file.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
                Some(Source::Stream(Box::new(StreamDecoder::open(Origin::Memory(bytes, ext), mono)?)))
            }
            // Streamed from disk.
            LoadType::Streaming => {
                Some(Source::Stream(Box::new(StreamDecoder::open(Origin::File(file.to_owned()), mono)?)))
            }
        }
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
        let Some(source) = self.open_source(&file, &import) else {
            log_warn!("AudioSource: failed to open '{rel}'");
            return false;
        };

        let spatial = src.spatial_blend > 0.01;
        let pos = scene.position(owner);
        let listener = self.listener;
        let Some(output) = &self.output else { return false };
        let mut g = lock(&output.graph);
        let group = g.find_group(if src.group.is_empty() { "Master" } else { &src.group }).unwrap_or(0);
        let mut v = Voice::new(source, group, g.sample_rate);
        v.volume = if src.mute { 0.0 } else { src.volume };
        v.pitch = src.pitch;
        v.looping = src.looping;
        if spatial {
            (v.pan, v.doppler) = spatialize(&listener, pos, Vec3::ZERO, src);
            if src.rolloff_mode == 2 {
                v.volume *= custom_gain(&listener, pos, src);
            }
        }
        g.voices.insert(component, v);
        drop(g);
        self.voices
            .insert(component, VoiceState { last_pos: spatial.then_some(pos), virtualized: false, audibility: 1.0 });
        true
    }

    pub fn stop(&mut self, component: ObjectId) {
        if self.voices.remove(&component).is_some()
            && let Some(mut g) = self.graph()
        {
            g.voices.remove(&component);
        }
    }

    pub fn is_playing(&self, component: ObjectId) -> bool {
        self.voices.contains_key(&component)
            && self.graph().is_some_and(|g| g.voices.get(&component).is_some_and(|v| v.playing))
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
        let now = Instant::now();
        let dt = (now - self.last_update).as_secs_f32().clamp(1e-4, 0.25);
        self.last_update = now;

        // The listener follows the first active AudioListener, or the main camera.
        let listener_ids: Vec<ObjectId> = scene.view::<AudioListener>().to_vec();
        let mut lt = listener_ids.iter().find_map(|&c| {
            let e = scene.component(c)?;
            (e.enabled && scene.active_in_hierarchy(e.owner)).then_some(e.owner)
        });
        if lt.is_none() {
            for &go in scene.objects() {
                if scene.find_component::<Camera>(go).is_some() && scene.active_in_hierarchy(go) {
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
        if let Some(mut g) = self.graph() {
            let r = &mut g.zone_reverb;
            r.wet = wet;
            r.room_size = room.unwrap_or(r.room_size);
            r.damping = damping.unwrap_or(r.damping);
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

        // Sources: positions, Doppler velocity, custom rolloff, audibility for the voice limit.
        let listener = self.listener;
        let mut finished = Vec::new();
        let mut ranks: Vec<(ObjectId, i32, f32)> = Vec::new();
        {
            let Some(output) = &self.output else { return };
            let mut g = lock(&output.graph);
            for (&id, state) in &mut self.voices {
                let (Some(src), Some(owner)) = (scene.get_as::<AudioSource>(id), scene.component_owner(id)) else {
                    finished.push(id);
                    continue;
                };
                let Some(v) = g.voices.get_mut(&id) else {
                    finished.push(id);
                    continue;
                };
                let mut gain = if src.mute { 0.0 } else { src.volume };
                let mut audibility = gain;
                if src.spatial_blend > 0.01 {
                    let p = scene.position(owner);
                    let velocity = state.last_pos.map_or(Vec3::ZERO, |last| (p - last) * (1.0 / dt));
                    state.last_pos = Some(p);
                    (v.pan, v.doppler) = spatialize(&listener, p, velocity, src);
                    let d = (p - lp).length();
                    if src.rolloff_mode == 2 {
                        let k = custom_gain(&listener, p, src);
                        gain *= k;
                        audibility *= k;
                    } else if src.rolloff_mode == 1 {
                        let norm = (d - src.min_distance) / (src.max_distance - src.min_distance).max(1e-3);
                        audibility *= 1.0 - norm.clamp(0.0, 1.0);
                    } else {
                        audibility *= src.min_distance / d.max(src.min_distance);
                    }
                } else {
                    v.pan = [1.0, 1.0];
                    v.doppler = 1.0;
                }
                state.audibility = audibility;
                let group_volume =
                    if src.group.is_empty() { 1.0 } else { self.group_volumes.get(&src.group).copied().unwrap_or(1.0) };
                ranks.push((id, src.priority, audibility * group_volume));
                if !state.virtualized {
                    v.volume = gain;
                }
                v.pitch = src.pitch;
                if !v.playing && !src.looping {
                    finished.push(id);
                }
            }
        }
        for id in finished {
            self.stop(id);
        }

        // Voice limit: lower priority value wins, then the louder voice; the rest keep playing silently.
        ranks.sort_by(|a, b| a.1.cmp(&b.1).then(b.2.total_cmp(&a.2)));
        let Some(output) = &self.output else { return };
        let mut g = lock(&output.graph);
        for (i, (id, _, _)) in ranks.iter().enumerate() {
            let (Some(state), Some(v)) = (self.voices.get_mut(id), g.voices.get_mut(id)) else { continue };
            let virt = i >= self.max_real_voices;
            if virt != state.virtualized {
                state.virtualized = virt;
                if virt {
                    v.volume = 0.0;
                } else if let Some(src) = scene.get_as::<AudioSource>(*id) {
                    v.volume = if src.mute { 0.0 } else { src.volume };
                }
            }
        }
    }
}

/// The custom curve's gain at the source's distance (normalized by maxDistance).
fn custom_gain(l: &Listener, pos: Vec3, src: &AudioSource) -> f32 {
    let d = (pos - l.pos).length();
    custom_rolloff(&src.custom_rolloff, (d / src.max_distance.max(1e-3)).clamp(0.0, 1.0))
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
}
