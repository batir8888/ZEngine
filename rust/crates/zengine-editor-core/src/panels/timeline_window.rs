//! Timeline window state and forwarding hooks (implementation in `zengine-editor-graphs`).

use std::collections::HashMap;

use zengine_core::Json;
use zengine_scene::ObjectId;

use crate::app::EditorApp;
use crate::panels::canvas_uitk::Canvas;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Drag {
    #[default]
    None,
    Scrub,
    Move,
    TrimL,
    TrimR,
    Marker,
    Pan,
}

#[derive(Clone, Debug, Default)]
pub struct Snap {
    pub active: bool,
    pub props: HashMap<ObjectId, Json>,
    pub transform: (zengine_math::Vec3, zengine_math::Quat, zengine_math::Vec3),
}

pub struct State {
    pub director_object: ObjectId,
    pub asset_ref: String,
    pub loaded_ref: String,
    pub doc: Json,
    pub custom_types: Json,
    pub types_gen: i32,
    pub time: f64,
    pub add_time: f64,
    pub drag_start: f64,
    pub drag_mouse: f32,
    pub pixels_per_second: f32,
    pub preview: bool,
    pub playing: bool,
    pub snap: bool,
    pub locked: bool,
    pub dragging: bool,
    pub dirty_doc: bool,
    pub edit_pending: bool,
    pub was_dirty: bool,
    pub sel_track: i32,
    pub sel_clip: i32,
    pub sel_marker: i32,
    pub scroll_x: f32,
    pub scroll_y: f32,
    pub drag_kind: Drag,
    pub drag_track: i32,
    pub drag_item: i32,
    pub ctx_track: i32,
    pub snapshot: HashMap<ObjectId, Snap>,
    pub changed: bool,
    pub edited: bool,
    pub lanes: Canvas,
}

impl Default for State {
    fn default() -> Self {
        Self {
            director_object: 0,
            asset_ref: String::new(),
            loaded_ref: String::new(),
            doc: Json::Null,
            custom_types: Json::Array(Vec::new()),
            types_gen: -1,
            time: 0.0,
            add_time: 0.0,
            drag_start: 0.0,
            drag_mouse: 0.0,
            pixels_per_second: 120.0,
            preview: false,
            playing: false,
            snap: true,
            locked: false,
            dragging: false,
            dirty_doc: false,
            edit_pending: false,
            was_dirty: false,
            sel_track: -1,
            sel_clip: -1,
            sel_marker: -1,
            scroll_x: 0.0,
            scroll_y: 0.0,
            drag_kind: Drag::None,
            drag_track: -1,
            drag_item: -1,
            ctx_track: -1,
            snapshot: HashMap::new(),
            changed: false,
            edited: false,
            lanes: Canvas::new("Timeline Lanes"),
        }
    }
}

impl EditorApp {
    pub fn timeline_load(&mut self) {
        (crate::hooks::get().graphs.timeline_load)(self);
    }
    pub fn timeline_save(&mut self) {
        (crate::hooks::get().graphs.timeline_save)(self);
    }
    pub fn timeline_duration(&self) -> f64 {
        (crate::hooks::get().graphs.timeline_duration)(self)
    }
    pub fn timeline_preview_at(&mut self, time: f64, rebuild: bool) {
        (crate::hooks::get().graphs.timeline_preview_at)(self, time, rebuild);
    }
    pub fn stop_timeline_preview(&mut self) {
        (crate::hooks::get().graphs.stop_timeline_preview)(self);
    }
    pub fn draw_timeline_window(&mut self) {
        (crate::hooks::get().graphs.draw_timeline_window)(self);
    }
    pub fn timeline_test_command(&mut self, c: &str) -> bool {
        (crate::hooks::get().graphs.timeline_test_command)(self, c)
    }
    pub fn timeline_track(&mut self, ti: usize) -> Option<&mut Json> {
        self.timeline_window.doc.get_mut("tracks").and_then(Json::as_array_mut)?.get_mut(ti)
    }
    pub fn timeline_item(&mut self, ti: usize, list: &str, i: usize) -> Option<&mut Json> {
        self.timeline_track(ti)?.get_mut(list).and_then(Json::as_array_mut)?.get_mut(i)
    }
    pub fn timeline_next_track_id(&self) -> i64 {
        let max = self
            .timeline_window
            .doc
            .get("tracks")
            .and_then(Json::as_array)
            .into_iter()
            .flatten()
            .filter_map(|t| t.get("id").and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64))))
            .max()
            .unwrap_or(0);
        max + 1
    }
}
