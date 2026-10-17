//! The mixing graph shared between the main thread and the output callback (the C++ miniaudio node graph):
//! voices -> their mixer group -> the group's effects -> the parent group ... -> Master -> zone reverb -> master
//! volume -> output. Everything is interleaved stereo at the output rate, rendered in blocks.
//!
//! The graph lives behind a mutex: the output callback locks it once per buffer, the main thread for short
//! parameter updates (play, stop, Update), so the callback never waits long.

use std::collections::BTreeMap;
use std::sync::Arc;

use zengine_core::ObjectId;

use crate::decode::{Pcm, StreamDecoder};
use crate::dsp::{CHANNELS, Delay, Distortion, PassFilter, PeakEq, Reverb};
use crate::mixer::{AudioEffect, AudioMixerAsset, AudioMixerGroup};

/// Frames rendered per block (group buffers are this long).
const BLOCK: usize = 256;

pub enum Effect {
    Lowpass(PassFilter),
    Highpass(PassFilter),
    Echo(Delay),
    ParamEq(PeakEq),
    Reverb(Box<Reverb>),
    Distortion(Distortion),
}

fn param(params: &BTreeMap<String, f32>, key: &str, def: f32) -> f32 {
    params.get(key).copied().unwrap_or(def)
}

impl Effect {
    /// The runtime node of an asset effect; None for an unknown type.
    pub fn new(fx: &AudioEffect, sample_rate: u32) -> Option<Self> {
        let sr = sample_rate as f32;
        let p = |k: &str, def: f32| param(&fx.params, k, def);
        Some(match fx.effect_type.as_str() {
            "Lowpass" => Effect::Lowpass(PassFilter::new(false, sr, p("cutoff", 5000.0), p("order", 2.0))),
            "Highpass" => Effect::Highpass(PassFilter::new(true, sr, p("cutoff", 200.0), p("order", 2.0))),
            "Echo" => {
                // The delay length is fixed when the graph is built (runtime changes only reach decay and wet).
                let frames = (p("delay", 300.0) * 0.001 * sr).max(1.0) as usize;
                let mut d = Delay::new(frames, p("decay", 0.5).clamp(0.0, 0.99));
                d.wet = p("wet", 0.5).clamp(0.0, 1.0);
                Effect::Echo(d)
            }
            "ParamEQ" => Effect::ParamEq(PeakEq::new(sr, p("gain", 6.0), p("q", 1.0), p("frequency", 1000.0))),
            "Reverb" => {
                let mut r = Reverb::new(sample_rate);
                r.room_size = p("roomSize", 0.6);
                r.damping = p("damping", 0.5);
                r.wet = p("wet", 0.35);
                Effect::Reverb(Box::new(r))
            }
            "Distortion" => Effect::Distortion(Distortion { drive: p("drive", 4.0), mix: p("mix", 1.0) }),
            _ => return None,
        })
    }

    /// Applies the asset effect's current parameters.
    pub fn configure(&mut self, params: &BTreeMap<String, f32>, sample_rate: u32) {
        let sr = sample_rate as f32;
        let p = |k: &str, def: f32| param(params, k, def);
        match self {
            Effect::Lowpass(f) => f.configure(sr, p("cutoff", 5000.0), p("order", 2.0)),
            Effect::Highpass(f) => f.configure(sr, p("cutoff", 200.0), p("order", 2.0)),
            Effect::Echo(d) => {
                d.decay = p("decay", 0.5).clamp(0.0, 0.99);
                d.wet = p("wet", 0.5).clamp(0.0, 1.0);
            }
            Effect::ParamEq(e) => e.configure(sr, p("gain", 6.0), p("q", 1.0), p("frequency", 1000.0)),
            Effect::Reverb(r) => {
                r.room_size = p("roomSize", 0.6);
                r.damping = p("damping", 0.5);
                r.wet = p("wet", 0.35);
            }
            Effect::Distortion(d) => {
                d.drive = p("drive", 4.0);
                d.mix = p("mix", 1.0);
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
    /// The mixer's volume (dB) and the runtime multiplier, combined into `gain`.
    pub volume_db: f32,
    pub gain: f32,
    /// The non-bypassed effects of the asset group, in order.
    pub effects: Vec<Effect>,
    buf: Vec<f32>,
}

// ---------------------------------------------------------------- voices

/// What a voice plays.
pub enum Source {
    /// Decompress on load: shared PCM.
    Pcm { pcm: Arc<Pcm>, pos: usize },
    /// Compressed in memory or streamed: decoded while playing.
    Stream(Box<StreamDecoder>),
}

impl Source {
    pub fn sample_rate(&self) -> u32 {
        match self {
            Source::Pcm { pcm, .. } => pcm.sample_rate,
            Source::Stream(d) => d.sample_rate,
        }
    }

    /// The next frame as stereo (mono is copied to both channels).
    fn read(&mut self) -> Option<[f32; 2]> {
        let f = match self {
            Source::Pcm { pcm, pos } => {
                let c = pcm.channels;
                let f = pcm.samples.get(*pos..*pos + c)?;
                *pos += c;
                f
            }
            Source::Stream(d) => d.next_frame()?,
        };
        Some(if f.len() == 1 { [f[0], f[0]] } else { [f[0], f[1]] })
    }

    fn rewind(&mut self) -> bool {
        match self {
            Source::Pcm { pos, .. } => {
                *pos = 0;
                true
            }
            Source::Stream(d) => d.rewind(),
        }
    }
}

/// A playing sound. The main thread sets the parameters; the callback advances the playback.
pub struct Voice {
    source: Source,
    pub group: usize,
    pub volume: f32,
    pub pitch: f32,
    /// Doppler pitch factor (3D sounds).
    pub doppler: f32,
    pub looping: bool,
    /// Per-channel gains of 3D sounds (attenuation and panning); 1 for 2D sounds.
    pub pan: [f32; 2],
    /// False once a non-looping sound reached its end.
    pub playing: bool,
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
    pub fn new(source: Source, group: usize, output_rate: u32) -> Self {
        let rate_ratio = source.sample_rate() as f64 / output_rate.max(1) as f64;
        Self {
            source,
            group,
            volume: 1.0,
            pitch: 1.0,
            doppler: 1.0,
            looping: false,
            pan: [1.0, 1.0],
            playing: true,
            rate_ratio,
            frac: 0.0,
            a: [0.0; 2],
            b: [0.0; 2],
            b_end: false,
            primed: false,
            last_gain: None,
        }
    }

    fn fetch(&mut self) -> Option<[f32; 2]> {
        if let Some(f) = self.source.read() {
            return Some(f);
        }
        if self.looping && self.source.rewind() {
            return self.source.read();
        }
        None
    }

    fn next_frame(&mut self, step: f64) -> [f32; 2] {
        if !self.primed {
            self.primed = true;
            match self.fetch() {
                Some(f) => self.a = f,
                None => {
                    self.playing = false;
                    return [0.0; 2];
                }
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
                self.playing = false;
                break;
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
        out
    }

    /// Mixes one block into `out` (stereo, `out.len() / 2` frames).
    fn mix(&mut self, out: &mut [f32]) {
        let frames = out.len() / CHANNELS;
        let target = [self.volume * self.pan[0], self.volume * self.pan[1]];
        let start = self.last_gain.unwrap_or(target);
        self.last_gain = Some(target);
        let step = self.rate_ratio * (self.pitch.max(0.0) * self.doppler.max(0.0)) as f64;
        for (i, frame) in out.as_chunks_mut::<CHANNELS>().0.iter_mut().enumerate() {
            if !self.playing {
                break;
            }
            let k = (i + 1) as f32 / frames as f32;
            let s = self.next_frame(step);
            for c in 0..CHANNELS {
                frame[c] += s[c] * (start[c] + (target[c] - start[c]) * k);
            }
        }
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
    pub voices: BTreeMap<ObjectId, Voice>,
    master: Vec<f32>,
}

impl Graph {
    pub fn new(sample_rate: u32) -> Self {
        let mut g = Self {
            sample_rate,
            volume: 1.0,
            groups: Vec::new(),
            zone_reverb: Reverb::new(sample_rate),
            voices: BTreeMap::new(),
            master: vec![0.0; BLOCK * CHANNELS],
        };
        g.build(&AudioMixerAsset::default());
        g
    }

    pub fn find_group(&self, name: &str) -> Option<usize> {
        self.groups.iter().position(|g| g.name == name)
    }

    /// Master (implicit when the mixer has none) and every group, parents first; each group's non-bypassed effects
    /// in order. Voices are dropped: they were attached to the old groups. Group volumes start at 0 dB (the mixer
    /// values are applied afterwards).
    pub fn build(&mut self, mixer: &AudioMixerAsset) {
        self.voices.clear();
        self.groups.clear();
        let mut zone = Reverb::new(self.sample_rate);
        zone.wet = 0.0;
        self.zone_reverb = zone;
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
            let effects =
                g.effects.iter().filter(|fx| !fx.bypass).filter_map(|fx| Effect::new(fx, self.sample_rate)).collect();
            self.groups.push(Group {
                name: g.name.clone(),
                parent,
                volume_db: g.volume_db,
                gain: 1.0,
                effects,
                buf: vec![0.0; BLOCK * CHANNELS],
            });
        }
    }

    /// Renders `out.len() / 2` interleaved stereo frames.
    pub fn render(&mut self, out: &mut [f32]) {
        for chunk in out.chunks_mut(BLOCK * CHANNELS) {
            let n = chunk.len();
            for g in &mut self.groups {
                g.buf[..n].fill(0.0);
            }
            for v in self.voices.values_mut() {
                if v.playing
                    && let Some(g) = self.groups.get_mut(v.group)
                {
                    v.mix(&mut g.buf[..n]);
                }
            }
            // Children before parents: volume, effects, then into the parent (or the master bus).
            self.master[..n].fill(0.0);
            for i in (0..self.groups.len()).rev() {
                let (head, tail) = self.groups.split_at_mut(i);
                let g = &mut tail[0];
                let buf = &mut g.buf[..n];
                if g.gain != 1.0 {
                    buf.iter_mut().for_each(|x| *x *= g.gain);
                }
                for e in &mut g.effects {
                    e.process(buf);
                }
                let dst = match g.parent {
                    Some(p) => &mut head[p].buf[..n],
                    None => &mut self.master[..n],
                };
                dst.iter_mut().zip(buf.iter()).for_each(|(d, s)| *d += s);
            }
            self.zone_reverb.process(&mut self.master[..n]);
            for (o, m) in chunk.iter_mut().zip(&self.master[..n]) {
                *o = m * self.volume;
            }
        }
    }
}
