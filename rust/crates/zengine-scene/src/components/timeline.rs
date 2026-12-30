//! Timeline playback.

use serde_json::Map;
use zengine_core::{Json, ObjectId};

use super::ref_id;
use crate::{Component, describe_fields, p, p_asset};

/// Plays a Timeline asset (FR-ANM-05); the timeline itself runs in the scripting layer (ZEngine.Timeline).
#[derive(Clone, Debug)]
pub struct PlayableDirector {
    /// `.timeline` asset reference.
    pub timeline: String,
    pub play_on_awake: bool,
    /// 0 hold, 1 loop, 2 none.
    pub wrap_mode: i32,
    pub initial_time: f32,
    /// 0 game time, 1 unscaled game time, 2 manual.
    pub update_mode: i32,
    /// Track id -> `{"$ref": GameObject id}`.
    pub bindings: Json,
}

impl Default for PlayableDirector {
    fn default() -> Self {
        Self {
            timeline: String::new(),
            play_on_awake: true,
            wrap_mode: 0,
            initial_time: 0.0,
            update_mode: 0,
            bindings: Json::Object(Map::new()),
        }
    }
}

impl Component for PlayableDirector {
    fn type_name(&self) -> &'static str {
        "PlayableDirector"
    }
    describe_fields!(self, ar => {
        const WRAP: &[&str] = &["Hold", "Loop", "None"];
        const UPDATE: &[&str] = &["Game Time", "Unscaled Game Time", "Manual"];
        asset_ref(p_asset("timeline", "Timeline"), self.timeline);
        bool(p("playOnAwake"), self.play_on_awake);
        choice(p("wrapMode"), self.wrap_mode, WRAP);
        float(p("initialTime"), self.initial_time);
        choice(p("updateMode"), self.update_mode, UPDATE);
        raw(p("bindings").hidden(), self.bindings);
        on_read {
            if !self.bindings.is_object() {
                self.bindings = Json::Object(Map::new());
            }
        };
    });
    fn remap_object_refs(&mut self, map: &dyn Fn(ObjectId) -> ObjectId) {
        // nlohmann's items() walks object values and array elements alike.
        let values: Box<dyn Iterator<Item = &mut Json>> = match &mut self.bindings {
            Json::Object(o) => Box::new(o.values_mut()),
            Json::Array(a) => Box::new(a.iter_mut()),
            _ => return,
        };
        for v in values {
            if let Some(id) = ref_id(v) {
                v["$ref"] = Json::from(map(id));
            }
        }
    }
}
