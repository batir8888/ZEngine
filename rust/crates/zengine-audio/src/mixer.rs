//! Mixer asset (`.mixer`) and audio import settings (the "importer" object of a clip's .meta).
//!
//! Port of `AudioMixerAsset`, `AudioImportSettings`, `DbToLinear` / `LinearToDb` from Audio.h / Audio.cpp. The JSON
//! matches the C++ output: maps are `std::map` there, so parameters, snapshot values and exposed names are written
//! in key order (`BTreeMap` here).

use std::collections::BTreeMap;

use serde_json::{Map, json};
use zengine_core::Json;

pub fn db_to_linear(db: f32) -> f32 {
    if db <= -79.9 { 0.0 } else { 10f32.powf(db / 20.0) }
}

pub fn linear_to_db(v: f32) -> f32 {
    if v <= 1e-4 { -80.0 } else { 20.0 * v.log10() }
}

fn f32_json(v: f32) -> Json {
    json!(v as f64)
}

fn value_str(j: &Json, key: &str) -> String {
    j.get(key).and_then(Json::as_str).unwrap_or_default().to_owned()
}

/// Numeric entries of a JSON object (others are skipped, as in C++).
fn number_map(j: Option<&Json>) -> BTreeMap<String, f32> {
    let mut out = BTreeMap::new();
    if let Some(o) = j.and_then(Json::as_object) {
        for (k, v) in o {
            if let Some(x) = v.as_f64() {
                out.insert(k.clone(), x as f32);
            }
        }
    }
    out
}

fn map_json(m: &BTreeMap<String, f32>) -> Json {
    Json::Object(m.iter().map(|(k, v)| (k.clone(), f32_json(*v))).collect())
}

/// One effect of a mixer group. Types: "Lowpass" (cutoff, order), "Highpass" (cutoff, order), "Echo" (delay ms,
/// decay, wet), "Reverb" (roomSize, damping, wet), "Distortion" (drive, mix), "ParamEQ" (frequency, gain dB, q).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioEffect {
    pub effect_type: String,
    pub params: BTreeMap<String, f32>,
    pub bypass: bool,
}

impl AudioEffect {
    /// An effect of `effect_type` with the given parameters (not bypassed).
    pub fn new(effect_type: &str, params: &[(&str, f32)]) -> Self {
        Self {
            effect_type: effect_type.to_owned(),
            params: params.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect(),
            bypass: false,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioMixerGroup {
    pub name: String,
    /// Empty = child of Master.
    pub parent: String,
    pub volume_db: f32,
    pub effects: Vec<AudioEffect>,
}

impl AudioMixerGroup {
    pub fn new(name: &str, parent: &str) -> Self {
        Self { name: name.to_owned(), parent: parent.to_owned(), ..Default::default() }
    }
}

/// Values a snapshot sets: `"<Group>.volume"` (dB) and `"<Group>.<effect` index>`.<param>"`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioSnapshot {
    pub name: String,
    pub values: BTreeMap<String, f32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioMixerAsset {
    pub groups: Vec<AudioMixerGroup>,
    pub snapshots: Vec<AudioSnapshot>,
    /// Script name -> value key.
    pub exposed: BTreeMap<String, String>,
}

impl AudioMixerAsset {
    pub const EFFECT_TYPES: &[&str] = &["Lowpass", "Highpass", "Echo", "Reverb", "Distortion", "ParamEQ"];

    pub fn default_params(effect_type: &str) -> BTreeMap<String, f32> {
        let p: &[(&str, f32)] = match effect_type {
            "Lowpass" => &[("cutoff", 5000.0), ("order", 2.0)],
            "Highpass" => &[("cutoff", 200.0), ("order", 2.0)],
            "Echo" => &[("delay", 300.0), ("decay", 0.5), ("wet", 0.5)],
            "Reverb" => &[("roomSize", 0.6), ("damping", 0.5), ("wet", 0.35)],
            "Distortion" => &[("drive", 4.0), ("mix", 1.0)],
            "ParamEQ" => &[("frequency", 1000.0), ("gain", 6.0), ("q", 1.0)],
            _ => &[],
        };
        p.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect()
    }

    pub fn find(&self, group: &str) -> Option<&AudioMixerGroup> {
        self.groups.iter().find(|g| g.name == group)
    }

    /// Every value key of the mixer with its current setting (what a new snapshot captures).
    pub fn values(&self) -> BTreeMap<String, f32> {
        let mut v = BTreeMap::new();
        for g in &self.groups {
            v.insert(format!("{}.volume", g.name), g.volume_db);
            for (i, e) in g.effects.iter().enumerate() {
                for (p, x) in &e.params {
                    v.insert(format!("{}.{i}.{p}", g.name), *x);
                }
            }
        }
        v
    }

    /// Direct lookup of `"<Group>.volume"` or `"<Group>.<effect index>.<param>"` without allocating a `BTreeMap`.
    pub fn get(&self, key: &str) -> Option<f32> {
        let (group, rest) = key.split_once('.')?;
        let g = self.groups.iter().find(|g| g.name == group)?;
        if rest == "volume" {
            return Some(g.volume_db);
        }
        let (idx, param) = rest.split_once('.')?;
        let e = g.effects.get(atoi(idx))?;
        e.params.get(param).copied()
    }

    /// Sets `"<Group>.volume"` or `"<Group>.<effect` index>`.<param>"` (a new parameter is added to the effect).
    pub fn set(&mut self, key: &str, value: f32) -> bool {
        let Some((group, rest)) = key.split_once('.') else { return false };
        let Some(g) = self.groups.iter_mut().find(|g| g.name == group) else { return false };
        if rest == "volume" {
            g.volume_db = value;
            return true;
        }
        let Some((idx, param)) = rest.split_once('.') else { return false };
        let Some(e) = g.effects.get_mut(atoi(idx)) else { return false };
        e.params.insert(param.to_owned(), value);
        true
    }

    pub fn to_json(&self) -> Json {
        let groups: Vec<Json> = self
            .groups
            .iter()
            .map(|g| {
                let effects: Vec<Json> = g
                    .effects
                    .iter()
                    .map(|e| {
                        let mut o = Map::new();
                        o.insert("type".into(), e.effect_type.clone().into());
                        o.insert("params".into(), map_json(&e.params));
                        if e.bypass {
                            o.insert("bypass".into(), true.into());
                        }
                        Json::Object(o)
                    })
                    .collect();
                json!({"name": g.name, "parent": g.parent, "volume": f32_json(g.volume_db), "effects": effects})
            })
            .collect();
        let snapshots: Vec<Json> =
            self.snapshots.iter().map(|s| json!({"name": s.name, "values": map_json(&s.values)})).collect();
        let exposed: Map<String, Json> = self.exposed.iter().map(|(k, v)| (k.clone(), v.clone().into())).collect();
        json!({"format": "zengine.mixer", "version": 1, "groups": groups, "snapshots": snapshots, "exposed": exposed})
    }

    /// Lenient: missing or mistyped fields fall back to defaults; groups without a name are dropped.
    pub fn from_json(j: &Json) -> Self {
        let mut m = Self::default();
        if !j.is_object() {
            return m;
        }
        for g in j.get("groups").and_then(Json::as_array).into_iter().flatten() {
            if !g.is_object() {
                continue;
            }
            let mut grp = AudioMixerGroup {
                name: value_str(g, "name"),
                parent: value_str(g, "parent"),
                volume_db: g.get("volume").and_then(Json::as_f64).unwrap_or(0.0) as f32,
                effects: Vec::new(),
            };
            for e in g.get("effects").and_then(Json::as_array).into_iter().flatten() {
                let effect_type = value_str(e, "type");
                let mut params = Self::default_params(&effect_type);
                params.extend(number_map(e.get("params")));
                let bypass = e.get("bypass").and_then(Json::as_bool).unwrap_or(false);
                grp.effects.push(AudioEffect { effect_type, params, bypass });
            }
            if !grp.name.is_empty() {
                m.groups.push(grp);
            }
        }
        m.snapshots.extend(
            j.get("snapshots")
                .and_then(Json::as_array)
                .into_iter()
                .flatten()
                .map(|s| AudioSnapshot { name: value_str(s, "name"), values: number_map(s.get("values")) }),
        );
        if let Some(o) = j.get("exposed").and_then(Json::as_object) {
            for (k, v) in o {
                if let Some(s) = v.as_str() {
                    m.exposed.insert(k.clone(), s.to_owned());
                }
            }
        }
        m
    }
}

/// `std::atoi` of an effect index ("2" -> 2; garbage -> 0).
pub(crate) fn atoi(s: &str) -> usize {
    let digits: String = s.trim_start().chars().take_while(char::is_ascii_digit).collect();
    digits.parse().unwrap_or(0)
}

// ---------------------------------------------------------------- import settings

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LoadType {
    /// Decoded to PCM once (cached, shared between voices).
    #[default]
    DecompressOnLoad = 0,
    /// The file bytes stay in memory and are decoded while playing.
    CompressedInMemory = 1,
    /// Decoded from disk while playing.
    Streaming = 2,
}

impl LoadType {
    pub const NAMES: [&str; 3] = ["DecompressOnLoad", "CompressedInMemory", "Streaming"];

    pub fn from_index(i: i32) -> Self {
        match i {
            1 => Self::CompressedInMemory,
            2 => Self::Streaming,
            _ => Self::DecompressOnLoad,
        }
    }
}

/// Runtime audio engine configuration (`ProjectSettings`).
/// Zero values for `sample_rate` and `dsp_buffer_size` let the output device choose its default.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AudioConfig {
    pub sample_rate: u32,
    pub dsp_buffer_size: u32,
    pub speed_of_sound: f32,
    pub min_channel_gain: f32,
    pub stream_ahead_seconds: f32,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            sample_rate: 0,
            dsp_buffer_size: 0,
            speed_of_sound: 343.3,
            min_channel_gain: 0.2,
            stream_ahead_seconds: 0.5,
        }
    }
}

impl AudioConfig {
    pub fn clamped(mut self) -> Self {
        self.sample_rate = match self.sample_rate {
            0 => 0,
            r => r.clamp(8000, 192_000),
        };
        self.dsp_buffer_size = match self.dsp_buffer_size {
            0 => 0,
            n => n.clamp(64, 16_384),
        };
        self.speed_of_sound = self.speed_of_sound.clamp(10.0, 5000.0);
        self.min_channel_gain = self.min_channel_gain.clamp(0.0, 1.0);
        self.stream_ahead_seconds = self.stream_ahead_seconds.clamp(0.1, 5.0);
        self
    }
}

/// Audio import settings, stored in the clip's .meta.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioImportSettings {
    pub load_type: LoadType,
    pub force_to_mono: bool,
    /// Not saved (as in C++).
    pub load_in_background: bool,
    /// Optional target sample rate on decode (`0` = preserve source rate).
    pub sample_rate_override: u32,
    /// Decode/storage precision quality (`0..=1`, default `1.0` = full precision; lower values quantize PCM).
    pub quality: f32,
    /// Preload decoded audio data on scene load (default `true`).
    pub preload_audio_data: bool,
    /// Peak-normalize decoded PCM to full scale (default `false`).
    pub normalize: bool,
}

impl Default for AudioImportSettings {
    fn default() -> Self {
        Self {
            load_type: LoadType::default(),
            force_to_mono: false,
            load_in_background: false,
            sample_rate_override: 0,
            quality: 1.0,
            preload_audio_data: true,
            normalize: false,
        }
    }
}

impl AudioImportSettings {
    pub fn to_json(&self) -> Json {
        let mut o = serde_json::Map::new();
        o.insert("loadType".into(), json!(LoadType::NAMES[self.load_type as usize]));
        o.insert("forceToMono".into(), json!(self.force_to_mono));
        if self.load_in_background {
            o.insert("loadInBackground".into(), json!(true));
        }
        if self.sample_rate_override > 0 {
            o.insert("sampleRateOverride".into(), json!(self.sample_rate_override));
        }
        if self.quality < 0.999 {
            o.insert("quality".into(), json!(self.quality.clamp(0.0, 1.0)));
        }
        if !self.preload_audio_data {
            o.insert("preloadAudioData".into(), json!(false));
        }
        if self.normalize {
            o.insert("normalize".into(), json!(true));
        }
        Json::Object(o)
    }

    pub fn from_json(j: &Json) -> Self {
        let mut s = Self::default();
        if !j.is_object() {
            return s;
        }
        s.load_type = match j.get("loadType").and_then(Json::as_str).unwrap_or("DecompressOnLoad") {
            "Streaming" => LoadType::Streaming,
            "CompressedInMemory" => LoadType::CompressedInMemory,
            _ => LoadType::DecompressOnLoad,
        };
        s.force_to_mono = j.get("forceToMono").and_then(Json::as_bool).unwrap_or(false);
        s.load_in_background = j.get("loadInBackground").and_then(Json::as_bool).unwrap_or(false);
        s.sample_rate_override = j
            .get("sampleRateOverride")
            .and_then(Json::as_u64)
            .map_or(0, |v| if v == 0 { 0 } else { (v as u32).clamp(8000, 192_000) });
        s.quality = j.get("quality").and_then(Json::as_f64).map_or(1.0, |v| (v as f32).clamp(0.0, 1.0));
        s.preload_audio_data = j.get("preloadAudioData").and_then(Json::as_bool).unwrap_or(true);
        s.normalize = j.get("normalize").and_then(Json::as_bool).unwrap_or(false);
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixer_values_and_set() {
        let mut m = AudioMixerAsset::default();
        let mut g = AudioMixerGroup::new("SFX", "Master");
        g.effects.push(AudioEffect::new("Lowpass", &[("cutoff", 300.0)]));
        m.groups.push(g);
        assert!(m.set("SFX.volume", -6.0));
        assert!(m.set("SFX.0.order", 4.0));
        assert!(!m.set("SFX.1.cutoff", 1.0) && !m.set("Nope.volume", 0.0) && !m.set("SFX", 0.0));
        let v = m.values();
        assert_eq!(v["SFX.volume"], -6.0);
        assert_eq!(v["SFX.0.order"], 4.0);
        assert_eq!(v["SFX.0.cutoff"], 300.0);
        assert_eq!(db_to_linear(-80.0), 0.0);
        assert!((db_to_linear(-20.0) - 0.1).abs() < 1e-6);
        assert_eq!(linear_to_db(0.0), -80.0);
    }

    #[test]
    fn audio_import_and_config_defaults_and_roundtrip() {
        let def = AudioImportSettings::default();
        let j = def.to_json();
        assert!(j.get("sampleRateOverride").is_none());
        assert!(j.get("quality").is_none());
        assert!(j.get("normalize").is_none());
        assert!(j.get("preloadAudioData").is_none());
        let custom = AudioImportSettings {
            load_type: LoadType::CompressedInMemory,
            force_to_mono: true,
            load_in_background: false,
            sample_rate_override: 22_050,
            quality: 0.4,
            preload_audio_data: false,
            normalize: true,
        };
        let back = AudioImportSettings::from_json(&custom.to_json());
        assert_eq!(back, custom);
        let ac = AudioConfig { sample_rate: 48_000, dsp_buffer_size: 32, speed_of_sound: 5.0, ..Default::default() }
            .clamped();
        assert_eq!(ac.dsp_buffer_size, 64);
        assert!((ac.speed_of_sound - 10.0).abs() < 1e-5);
    }

    #[test]
    fn json_layout() {
        let mut m = AudioMixerAsset::default();
        let mut g = AudioMixerGroup::new("Master", "");
        let mut e = AudioEffect::new("Reverb", &[("wet", 0.35)]);
        e.bypass = true;
        g.effects.push(e);
        m.groups.push(g);
        m.snapshots.push(AudioSnapshot { name: "S".into(), values: m.values() });
        m.exposed.insert("W".into(), "Master.0.wet".into());
        let text = serde_json::to_string(&m.to_json()).unwrap();
        assert_eq!(
            text,
            r#"{"format":"zengine.mixer","version":1,"groups":[{"name":"Master","parent":"","volume":0.0,"effects":[{"type":"Reverb","params":{"wet":0.3499999940395355},"bypass":true}]}],"snapshots":[{"name":"S","values":{"Master.0.wet":0.3499999940395355,"Master.volume":0.0}}],"exposed":{"W":"Master.0.wet"}}"#
        );
        // Missing parameters come back with their defaults.
        let parsed = AudioMixerAsset::from_json(&m.to_json());
        assert_eq!(parsed.groups[0].effects[0].params.len(), 3);
        assert!(parsed.groups[0].effects[0].bypass);
        assert_eq!(parsed.exposed, m.exposed);
    }

    #[test]
    fn import_settings_json() {
        let s = AudioImportSettings {
            load_type: LoadType::Streaming,
            force_to_mono: true,
            load_in_background: false,
            ..Default::default()
        };
        assert_eq!(serde_json::to_string(&s.to_json()).unwrap(), r#"{"loadType":"Streaming","forceToMono":true}"#);
        assert_eq!(AudioImportSettings::from_json(&s.to_json()), s);
        assert_eq!(AudioImportSettings::from_json(&Json::Null), AudioImportSettings::default());
    }
}
