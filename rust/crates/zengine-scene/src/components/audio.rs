//! Audio components: listener, sources and reverb zones.

use zengine_core::Json;

use crate::{Component, describe_fields, p, p_asset, p_range};

#[derive(Clone, Debug, Default)]
pub struct AudioListener;

impl Component for AudioListener {
    fn type_name(&self) -> &'static str {
        "AudioListener"
    }
}

#[derive(Clone, Debug)]
pub struct AudioSource {
    /// Audio asset reference (wav / mp3 / flac).
    pub clip: String,
    pub volume: f32,
    pub pitch: f32,
    pub looping: bool,
    pub play_on_awake: bool,
    /// Mixer group ("" = master only).
    pub group: String,
    /// 0 = 2D, 1 = fully 3D.
    pub spatial_blend: f32,
    pub min_distance: f32,
    pub max_distance: f32,
    pub mute: bool,
    /// 0 = most important; decides which voices stay audible over the voice limit.
    pub priority: i32,
    pub doppler_level: f32,
    /// 0 logarithmic, 1 linear, 2 custom.
    pub rolloff_mode: i32,
    /// `[[normalized distance, gain], ...]`
    pub custom_rolloff: Json,
    /// When true, continues playing while `AudioListener.pause` is active.
    pub ignore_listener_pause: bool,
}

impl Default for AudioSource {
    fn default() -> Self {
        let point = |d: f32, g: f32| Json::Array(vec![Json::from(d), Json::from(g)]);
        Self {
            clip: String::new(),
            volume: 1.0,
            pitch: 1.0,
            looping: false,
            play_on_awake: true,
            group: String::new(),
            spatial_blend: 0.0,
            min_distance: 1.0,
            max_distance: 50.0,
            mute: false,
            priority: 128,
            doppler_level: 1.0,
            rolloff_mode: 0,
            custom_rolloff: Json::Array(vec![point(0.0, 1.0), point(1.0, 0.0)]),
            ignore_listener_pause: false,
        }
    }
}

impl Component for AudioSource {
    fn type_name(&self) -> &'static str {
        "AudioSource"
    }
    describe_fields!(self, ar => {
        const ROLLOFF: &[&str] = &["Logarithmic", "Linear", "Custom"];
        asset_ref(p_asset("clip", "Audio"), self.clip);
        float(p_range("volume", 0.0, 1.0), self.volume);
        float(p_range("pitch", 0.1, 3.0), self.pitch);
        bool(p("loop"), self.looping);
        bool(p("playOnAwake"), self.play_on_awake);
        text(p("group"), self.group);
        float(p_range("spatialBlend", 0.0, 1.0), self.spatial_blend);
        float(p("minDistance"), self.min_distance);
        float(p("maxDistance"), self.max_distance);
        bool(p("mute"), self.mute);
        int(p("priority"), self.priority);
        float(p_range("dopplerLevel", 0.0, 5.0), self.doppler_level);
        choice(p("rolloffMode"), self.rolloff_mode, ROLLOFF);
        bool(p("ignoreListenerPause"), self.ignore_listener_pause);
        raw(p("customRolloff").hidden(), self.custom_rolloff);
    });
}

/// While the listener is inside the zone, everything gets reverb (full within `min_distance`, none beyond
/// `max_distance`).
#[derive(Clone, Debug)]
pub struct AudioReverbZone {
    pub min_distance: f32,
    pub max_distance: f32,
    pub room_size: f32,
    pub damping: f32,
    pub wet: f32,
}

impl Default for AudioReverbZone {
    fn default() -> Self {
        Self { min_distance: 10.0, max_distance: 15.0, room_size: 0.7, damping: 0.5, wet: 0.4 }
    }
}

impl Component for AudioReverbZone {
    fn type_name(&self) -> &'static str {
        "AudioReverbZone"
    }
    describe_fields!(self, ar => {
        float(p("minDistance"), self.min_distance);
        float(p("maxDistance"), self.max_distance);
        float(p_range("roomSize", 0.0, 1.0), self.room_size);
        float(p_range("damping", 0.0, 1.0), self.damping);
        float(p_range("wet", 0.0, 1.0), self.wet);
    });
}
