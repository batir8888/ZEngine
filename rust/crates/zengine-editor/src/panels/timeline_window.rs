//! The Timeline window's logic (C++ `TimelineWindow.cpp`, FR-ANM-05): the edited PlayableDirector and timeline
//! asset, loading / saving, preview (scene snapshot and restore), duration, track colours and bindings, and the
//! lanes canvas (clips: move, trim, ease; markers; ruler and scrubbing; drops; lane context menu). The toolkit
//! panels (toolbar, track headers, inspector) are in `timeline_uitk`.
//!
//! The `.timeline` document is edited as JSON (`State::doc`, the file's format: `{"format": "zengine.timeline",
//! "version", "frameRate", "duration"?, "tracks": [{"id", "type", "name", "muted"?, "locked"?, "clips": [...],
//! "markers": [...]}]}`), saved with 2-space indentation like the C++ editor. Previewing in edit mode runs the
//! managed Playables (`timelinePreview` / `timelinePreviewStop` script calls); the scene is restored when the preview
//! ends. Automation: `"timeline-time:<t>"`, `"timeline-select:<track> <clip>"`, "timeline-stop" ("timeline" opens the
//! window, in `automation`).

use std::collections::HashMap;

use serde_json::json;
use zengine_core::{Json, ObjectId, files};
use zengine_engine::PlayState;
use zengine_math::Vec2;
use zengine_scene::components::PlayableDirector;
use zengine_ui::uitk::{Cursor, Key};

use crate::app::EditorApp;
use crate::component_ops::{component_props, set_component_props};
use crate::gui;
use crate::menu;
use crate::panels::canvas_uitk::Canvas;
use crate::theme;

const HEADER_W: f32 = 230.0;
const TRACK_H: f32 = 46.0;
const RULER_H: f32 = 24.0;

/// What a drag on the lanes does.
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

/// An object's state before the preview posed it.
#[derive(Clone, Debug, Default)]
pub struct Snap {
    pub active: bool,
    /// Component id -> properties.
    pub props: HashMap<ObjectId, Json>,
    /// The Transform (local position, rotation, scale; not a component here).
    pub transform: (zengine_math::Vec3, zengine_math::Quat, zengine_math::Vec3),
}

/// C++ `TimelineState` (+ `timelineChanged_`, `timelineEdited_`).
pub struct State {
    pub director_object: ObjectId,
    pub asset_ref: String,
    pub loaded_ref: String,
    pub doc: Json,
    /// Custom track types from scripts (`timelineTypes`).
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
    /// A structural change by the toolkit panels (saved this frame).
    pub changed: bool,
    /// A value edit by the toolkit panels (saved when the edit ends).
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

// ------------------------------------------------------------------ JSON helpers

pub(crate) fn jf(j: &Json, k: &str, def: f64) -> f64 {
    j.get(k).and_then(Json::as_f64).unwrap_or(def)
}
pub(crate) fn js(j: &Json, k: &str, def: &str) -> String {
    j.get(k).and_then(Json::as_str).unwrap_or(def).to_string()
}
pub(crate) fn jb(j: &Json, k: &str, def: bool) -> bool {
    j.get(k).and_then(Json::as_bool).unwrap_or(def)
}
pub(crate) fn ji(j: &Json, k: &str, def: i64) -> i64 {
    j.get(k).and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64))).unwrap_or(def)
}
/// `j[k]` as an array (made one when missing or not an array).
pub(crate) fn arr<'a>(j: &'a mut Json, k: &str) -> &'a mut Vec<Json> {
    if !j.is_object() {
        *j = Json::Object(Default::default());
    }
    let v = &mut j[k];
    if !v.is_array() {
        *v = Json::Array(Vec::new());
    }
    v.as_array_mut().expect("array")
}
fn len_of(j: &Json, k: &str) -> usize {
    j.get(k).and_then(Json::as_array).map_or(0, Vec::len)
}

/// The colour of a track type.
pub fn track_color(ty: &str, custom: &Json) -> gui::Col32 {
    match ty {
        "Animation" => return gui::rgba(70, 120, 200, 255),
        "Audio" => return gui::rgba(220, 150, 50, 255),
        "Activation" => return gui::rgba(80, 170, 90, 255),
        "Control" => return gui::rgba(150, 90, 190, 255),
        "Signal" => return gui::rgba(200, 80, 80, 255),
        _ => {}
    }
    for t in custom.as_array().into_iter().flatten() {
        if js(t, "name", "") == ty
            && let Some(c) = t.get("color")
        {
            let ch = |i: usize| (c.get(i).and_then(Json::as_f64).unwrap_or(0.0) as f32 * 255.0) as u32;
            return gui::rgba(ch(0), ch(1), ch(2), 255);
        }
    }
    gui::rgba(120, 120, 140, 255)
}

/// The component a track binds to (empty: any GameObject).
pub fn binding_component(ty: &str, custom: &Json) -> String {
    match ty {
        "Animation" => return "Animator".into(),
        "Audio" => return "AudioSource".into(),
        "Activation" | "Signal" | "Control" => return String::new(),
        _ => {}
    }
    for t in custom.as_array().into_iter().flatten() {
        if js(t, "name", "") == ty {
            let b = js(t, "binding", "");
            return if b == "GameObject" || b == "Transform" { String::new() } else { b };
        }
    }
    String::new()
}

pub fn snap_time(t: f64, fps: f64, snap: bool) -> f64 {
    if !snap || fps <= 0.0 {
        return t.max(0.0);
    }
    ((t * fps).round() / fps).max(0.0)
}

/// Seconds of a document: its "duration", else the end of its last clip or marker.
pub fn timeline_doc_duration(doc: &Json) -> f64 {
    let mut d = jf(doc, "duration", 0.0);
    if d > 0.0 {
        return d;
    }
    for t in doc.get("tracks").and_then(Json::as_array).into_iter().flatten() {
        for c in t.get("clips").and_then(Json::as_array).into_iter().flatten() {
            d = d.max(jf(c, "start", 0.0) + jf(c, "duration", 1.0));
        }
        for m in t.get("markers").and_then(Json::as_array).into_iter().flatten() {
            d = d.max(jf(m, "time", 0.0));
        }
    }
    d
}

impl EditorApp {
    pub fn track_color_of(&self, ty: &str) -> gui::Col32 {
        track_color(ty, &self.timeline_window.custom_types)
    }
    pub fn track_binding_component(&self, ty: &str) -> String {
        binding_component(ty, &self.timeline_window.custom_types)
    }

    /// The PlayableDirector component being edited.
    pub fn timeline_director(&self) -> Option<ObjectId> {
        let scene = self.scene();
        scene.find_component::<PlayableDirector>(self.timeline_window.director_object)
    }

    /// The edited director's GameObject name.
    pub fn timeline_director_name(&self) -> Option<String> {
        self.timeline_director()?;
        self.scene().get(self.timeline_window.director_object).map(|g| g.name.clone())
    }

    /// Reads `asset_ref` into the document (a new empty timeline when the file is missing or invalid).
    pub fn timeline_load(&mut self) {
        let s = &mut self.timeline_window;
        s.doc = Json::Null;
        s.loaded_ref = s.asset_ref.clone();
        if s.asset_ref.is_empty() {
            return;
        }
        let file = {
            let db = self.db();
            db.absolute_path(&db.path_from_ref(&self.timeline_window.asset_ref))
        };
        let s = &mut self.timeline_window;
        if let Ok(text) = files::read_text_file(&file) {
            s.doc = serde_json::from_str(&text).unwrap_or(Json::Null);
        }
        if !s.doc.is_object() {
            s.doc = json!({"format": "zengine.timeline", "version": 1, "frameRate": 60, "tracks": []});
        }
        if s.doc.get("tracks").is_none() {
            s.doc["tracks"] = Json::Array(Vec::new());
        }
    }

    pub fn timeline_save(&mut self) {
        if self.timeline_window.asset_ref.is_empty() || !self.timeline_window.doc.is_object() {
            return;
        }
        let file = {
            let db = self.db();
            db.absolute_path(&db.path_from_ref(&self.timeline_window.asset_ref))
        };
        let _ = files::write_text_file(&file, &(crate::json_dump(&self.timeline_window.doc, 2) + "\n"));
        self.timeline_window.dirty_doc = false;
        if self.timeline_window.preview {
            let t = self.timeline_window.time;
            self.timeline_preview_at(t, true);
        }
    }

    pub fn timeline_duration(&self) -> f64 {
        timeline_doc_duration(&self.timeline_window.doc)
    }

    /// Edit-mode preview at `time`: the first evaluation remembers every object's state (restored by
    /// [`EditorApp::stop_timeline_preview`]); `rebuild` re-creates the playable graph (the asset changed).
    pub fn timeline_preview_at(&mut self, time: f64, rebuild: bool) {
        let e = self.engine.clone();
        let Some(d) = self.timeline_director() else { return };
        if e.state() != PlayState::Edit || !e.scripts().ready() {
            return;
        }
        if !self.timeline_window.preview {
            let mut snapshot = HashMap::new();
            {
                let mut scene = e.scene().borrow_mut();
                let objects = scene.objects().to_vec();
                for go in objects {
                    let Some(g) = scene.get(go) else { continue };
                    let active = g.active_self();
                    let comps = g.components().to_vec();
                    let props = comps.into_iter().map(|c| (c, component_props(&mut scene, c))).collect();
                    let t = scene.transform(go);
                    let transform = (t.local_position, t.local_rotation, t.local_scale);
                    snapshot.insert(go, Snap { active, props, transform });
                }
            }
            self.timeline_window.snapshot = snapshot;
            self.timeline_window.preview = true;
            self.timeline_window.was_dirty = e.scene_dirty();
        }
        if rebuild {
            e.scripts().call(&json!({"cmd": "timelinePreviewStop", "director": d}));
        }
        e.scripts().call(&json!({"cmd": "timelinePreview", "director": d, "time": time}));
    }

    /// Restores the scene posed by a timeline preview (before saving, playing, opening scenes).
    pub fn stop_timeline_preview(&mut self) {
        if !self.timeline_window.preview {
            return;
        }
        let e = self.engine.clone();
        if e.scripts().ready() {
            e.scripts().call(&json!({"cmd": "timelinePreviewStop"}));
        }
        let snapshot = std::mem::take(&mut self.timeline_window.snapshot);
        {
            let mut scene = e.scene().borrow_mut();
            for (id, snap) in &snapshot {
                if !scene.is_alive(*id) {
                    continue;
                }
                scene.set_active(*id, snap.active);
                {
                    let mut t = scene.transform_mut(*id);
                    (t.local_position, t.local_rotation, t.local_scale) = snap.transform;
                }
                for (cid, props) in &snap.props {
                    if scene.component(*cid).is_some() {
                        set_component_props(&mut scene, *cid, props);
                    }
                }
                scene.mark_dirty(*id);
            }
        }
        self.timeline_window.preview = false;
        self.timeline_window.playing = false;
        if !self.timeline_window.was_dirty {
            e.clear_scene_dirty();
        }
    }

    pub fn draw_timeline_window(&mut self) {
        self.dock_window(
            "Timeline",
            Vec2::new(1100.0, 420.0),
            |a| &mut a.show.timeline,
            |app| app.draw_timeline_content(),
        );
        if !self.show.timeline {
            self.stop_timeline_preview();
        }
    }

    fn draw_timeline_content(&mut self) {
        let e = self.engine.clone();
        // Follow the selection: a GameObject with a PlayableDirector, or a .timeline asset.
        let sel_dir = {
            let scene = self.scene();
            scene.is_alive(self.selected) && scene.find_component::<PlayableDirector>(self.selected).is_some()
        };
        if sel_dir && self.selected != self.timeline_window.director_object && !self.timeline_window.locked {
            self.stop_timeline_preview();
            self.timeline_window.director_object = self.selected;
        }
        let dir = self.timeline_director();
        let mut want = dir.and_then(|d| self.scene().get_as::<PlayableDirector>(d).map(|p| p.timeline.clone()));
        if dir.is_none() && !self.selected_asset.is_empty() {
            let db = self.db();
            if let Some(r) = db.find_by_path(&self.selected_asset)
                && r.asset_type == zengine_assets::AssetType::Timeline
            {
                want = Some(r.guid.to_string());
            }
        }
        let want = want.unwrap_or_default();
        if want.is_empty() {
            self.toolkit_window("Timeline Start", |f, a| a.build_timeline_empty_ui(f), None, 0.0, 0.0);
            return;
        }
        self.timeline_window.asset_ref = want;
        if self.timeline_window.loaded_ref != self.timeline_window.asset_ref {
            self.stop_timeline_preview();
            self.timeline_load();
        }
        if !self.timeline_window.doc.is_object() {
            return;
        }
        if e.scripts().ready() && self.timeline_window.types_gen != e.scripts().code_generation() {
            self.timeline_window.types_gen = e.scripts().code_generation();
            let t = e.scripts().call(&json!({"cmd": "timelineTypes"}));
            self.timeline_window.custom_types = if t.is_array() { t } else { Json::Array(Vec::new()) };
        }
        let n_tracks = len_of(&self.timeline_window.doc, "tracks");

        // ---- toolbar (a UI Toolkit strip)
        self.toolkit_window("Timeline Toolbar", |f, a| a.build_timeline_toolbar_ui(f), None, 24.0, 0.0);
        if self.timeline_window.playing && self.timeline_window.preview {
            self.timeline_window.time += self.delta_time as f64;
            if self.timeline_window.time > self.timeline_duration() {
                self.timeline_window.time = 0.0;
            }
            let t = self.timeline_window.time;
            self.timeline_preview_at(t, false);
        }

        // ---- tracks and lanes: the track headers (a toolkit panel) beside the lanes (a canvas)
        let bottom_h = 176.0;
        let (area_at, area_avail) = (gui::cursor_screen_pos(), gui::content_region_avail());
        let area_h = (area_avail.y - bottom_h).max(60.0);
        let content_h = RULER_H + n_tracks as f32 * TRACK_H + 40.0;
        let s = &mut self.timeline_window;
        s.scroll_y = s.scroll_y.clamp(0.0, (content_h - area_h).max(0.0));
        self.toolkit_panel("Timeline Tracks", |f, a| a.build_timeline_tracks_ui(f), None, area_h, HEADER_W);
        gui::set_cursor_screen_pos(Vec2::new(area_at.x + HEADER_W + 2.0, area_at.y));
        let mut lanes = std::mem::take(&mut self.timeline_window.lanes);
        let mut changed = false;
        lanes.draw("##tl", Vec2::new((area_avail.x - HEADER_W - 2.0).max(50.0), area_h), |dl| {
            changed = self.draw_timeline_lanes(dl, area_h, content_h);
        });
        self.timeline_window.lanes = lanes;
        gui::set_cursor_screen_pos(Vec2::new(area_at.x, area_at.y + area_h + 6.0));

        // ---- inspector for the selected clip / marker
        let avail = gui::content_region_avail();
        self.toolkit_window("Timeline Inspector", |f, a| a.build_timeline_inspector_ui(f), None, avail.y, avail.x);
        let s = &mut self.timeline_window;
        changed |= std::mem::take(&mut s.changed);
        let edited = std::mem::take(&mut s.edited);
        if edited {
            s.dirty_doc = true;
            s.edit_pending = true;
        }
        if s.edit_pending && !gui::is_mouse_down(0) && !gui::want_text_input() {
            s.edit_pending = false;
            changed = true;
        }
        if changed {
            self.timeline_save();
        } else if edited && self.timeline_window.preview {
            let t = self.timeline_window.time;
            self.timeline_preview_at(t, true);
        }
    }

    /// The lanes canvas: drawing and interaction. True when the document changed structurally (saved at once).
    fn draw_timeline_lanes(&mut self, dl: &mut Canvas, area_h: f32, content_h: f32) -> bool {
        let edit_mode = self.engine.state() == PlayState::Edit;
        let has_dir = self.timeline_director().is_some();
        let fps = jf(&self.timeline_window.doc, "frameRate", 60.0);
        let duration = self.timeline_duration();
        let mut changed = false;
        let (o, o1, m) = (dl.origin(), dl.max(), dl.mouse);
        let s = &mut self.timeline_window;
        let mut pps = s.pixels_per_second;
        let mut lane_x = o.x - s.scroll_x;
        let max_y = (content_h - area_h).max(0.0);
        let snap_on = s.snap && !dl.alt;

        // Wheel: scrolls the tracks; Shift scrolls in time, Ctrl zooms around the mouse. Middle drag pans.
        if dl.hovered && dl.wheel != 0.0 {
            if dl.ctrl {
                let t_under = ((m.x - lane_x) / pps).max(0.0);
                s.pixels_per_second = (pps * if dl.wheel > 0.0 { 1.15 } else { 1.0 / 1.15 }).clamp(30.0, 600.0);
                pps = s.pixels_per_second;
                s.scroll_x = (t_under * pps - (m.x - o.x)).max(0.0);
            } else if dl.shift {
                s.scroll_x = (s.scroll_x - dl.wheel * 60.0).max(0.0);
            } else {
                s.scroll_y = (s.scroll_y - dl.wheel * 40.0).clamp(0.0, max_y);
            }
            lane_x = o.x - s.scroll_x;
        }
        if dl.clicked(2) {
            s.drag_kind = Drag::Pan;
        }
        if s.drag_kind == Drag::Pan {
            if !dl.down(2) {
                s.drag_kind = Drag::None;
            } else {
                s.scroll_x = (s.scroll_x - dl.mouse_delta.x).max(0.0);
                s.scroll_y = (s.scroll_y - dl.mouse_delta.y).clamp(0.0, max_y);
                lane_x = o.x - s.scroll_x;
            }
        }
        let time_to_x = |t: f64| lane_x + t as f32 * pps;
        let x_to_time = |x: f32| ((x - lane_x) as f64 / pps as f64).max(0.0);
        let scroll_y = s.scroll_y;
        let track_y = |ti: usize| o.y + RULER_H + ti as f32 * TRACK_H - scroll_y;

        let tracks: Vec<Json> = s.doc.get("tracks").and_then(Json::as_array).cloned().unwrap_or_default();
        // Hit testing: the marker, clip (body or trim edge) or lane under the mouse.
        let (mut hit_track, mut hit_clip, mut hit_marker, mut hit_part) = (-1i32, -1i32, -1i32, 0);
        if dl.hovered && m.y >= o.y + RULER_H {
            for (ti, tr) in tracks.iter().enumerate() {
                let y = track_y(ti);
                if m.y < y || m.y >= y + TRACK_H {
                    continue;
                }
                hit_track = ti as i32;
                for (mi, mk) in tr.get("markers").and_then(Json::as_array).into_iter().flatten().enumerate() {
                    let (x, cy) = (time_to_x(jf(mk, "time", 0.0)), y + TRACK_H * 0.5);
                    if (m.x - x).abs() <= 8.0 && (m.y - cy).abs() <= 9.0 {
                        hit_marker = mi as i32;
                    }
                }
                if hit_marker < 0 {
                    for (ci, c) in tr.get("clips").and_then(Json::as_array).into_iter().flatten().enumerate() {
                        let (cs, cd) = (jf(c, "start", 0.0), jf(c, "duration", 1.0));
                        let (x0, x1) = (time_to_x(cs), time_to_x(cs + cd));
                        if m.x < x0 || m.x > x1 || m.y < y + 3.0 || m.y > y + TRACK_H - 5.0 {
                            continue;
                        }
                        let edge = 6.0f32.min((x1 - x0) * 0.25);
                        hit_clip = ci as i32;
                        hit_part = if m.x < x0 + edge {
                            2
                        } else if m.x > x1 - edge {
                            3
                        } else {
                            1
                        };
                    }
                }
                break;
            }
        }

        // ---- drawing
        dl.add_rect_filled(o, o1, theme::color("canvas"), 0.0);
        dl.push_clip_rect(Vec2::new(o.x, o.y + RULER_H), o1);
        for (ti, tr) in tracks.iter().enumerate() {
            let y = track_y(ti);
            if y > o1.y {
                break;
            }
            if y + TRACK_H < o.y + RULER_H {
                continue;
            }
            let ty = js(tr, "type", "Animation");
            let col = track_color(&ty, &s.custom_types);
            let muted = jb(tr, "muted", false);
            let bg = if muted { theme::color("canvas") } else { theme::color("canvas-ruler") };
            dl.add_rect_filled(Vec2::new(o.x, y), Vec2::new(o1.x, y + TRACK_H - 2.0), bg, 0.0);
            if s.sel_track == ti as i32 && s.sel_clip < 0 && s.sel_marker < 0 {
                dl.add_rect(
                    Vec2::new(o.x, y),
                    Vec2::new(o1.x, y + TRACK_H - 2.0),
                    gui::rgba(90, 120, 180, 255),
                    0.0,
                    1.0,
                );
            }
            for (ci, c) in tr.get("clips").and_then(Json::as_array).into_iter().flatten().enumerate() {
                let (cs, cd) = (jf(c, "start", 0.0), jf(c, "duration", 1.0));
                let (x0, x1) = (time_to_x(cs), time_to_x(cs + cd));
                if x1 < o.x || x0 > o1.x {
                    continue;
                }
                let sel = s.sel_track == ti as i32 && s.sel_clip == ci as i32;
                let hot = hit_track == ti as i32 && hit_clip == ci as i32;
                let fill = if sel {
                    gui::rgba(120, 160, 230, 255)
                } else {
                    (col & 0x00FF_FFFF) | if hot { 0xE000_0000 } else { 0xC000_0000 }
                };
                dl.add_rect_filled(Vec2::new(x0, y + 3.0), Vec2::new(x1, y + TRACK_H - 5.0), fill, 4.0);
                // Ease in / out ramps.
                let (ei, eo) = (jf(c, "easeIn", 0.0), jf(c, "easeOut", 0.0));
                let shade = gui::rgba(0, 0, 0, 70);
                if ei > 0.0 {
                    let (a, b) = (Vec2::new(x0, y + 3.0), Vec2::new(time_to_x(cs + ei), y + 3.0));
                    dl.add_triangle_filled(a, b, Vec2::new(x0, y + TRACK_H - 5.0), shade);
                }
                if eo > 0.0 {
                    let (a, b) = (Vec2::new(x1, y + 3.0), Vec2::new(time_to_x(cs + cd - eo), y + 3.0));
                    dl.add_triangle_filled(a, b, Vec2::new(x1, y + TRACK_H - 5.0), shade);
                }
                dl.push_clip_rect(
                    Vec2::new(x0.max(o.x), y.max(o.y + RULER_H)),
                    Vec2::new(x1.min(o1.x), (y + TRACK_H).min(o1.y)),
                );
                dl.add_text(Vec2::new(x0 + 5.0, y + 9.0), gui::rgba(245, 245, 250, 255), &js(c, "name", "Clip"));
                dl.pop_clip_rect();
            }
            for (mi, mk) in tr.get("markers").and_then(Json::as_array).into_iter().flatten().enumerate() {
                let (x, cy) = (time_to_x(jf(mk, "time", 0.0)), y + TRACK_H * 0.5);
                let sel = s.sel_track == ti as i32 && s.sel_marker == mi as i32;
                let c = if sel { gui::rgba(255, 220, 120, 255) } else { gui::rgba(230, 110, 110, 255) };
                dl.add_quad_filled(
                    Vec2::new(x, cy - 8.0),
                    Vec2::new(x + 7.0, cy),
                    Vec2::new(x, cy + 8.0),
                    Vec2::new(x - 7.0, cy),
                    c,
                );
                dl.add_text(Vec2::new(x + 9.0, cy - 7.0), gui::rgba(220, 220, 225, 255), &js(mk, "name", ""));
            }
        }
        dl.pop_clip_rect();
        // Ruler.
        dl.add_rect_filled(o, Vec2::new(o1.x, o.y + RULER_H), theme::color("canvas-ruler"), 0.0);
        let step = if pps > 200.0 {
            0.1
        } else if pps > 80.0 {
            0.5
        } else {
            1.0
        };
        let mut tt = (s.scroll_x as f64 / pps as f64 / step).floor() * step;
        while time_to_x(tt) < o1.x {
            let x = time_to_x(tt);
            let major = ((tt + 1e-6) % 1.0).abs() < 1e-3;
            dl.add_line(
                Vec2::new(x, o.y + if major { 6.0 } else { 14.0 }),
                Vec2::new(x, o.y + RULER_H),
                theme::color("canvas-text"),
                1.0,
            );
            if major {
                dl.add_text(Vec2::new(x + 3.0, o.y + 2.0), theme::color("canvas-text"), &format!("{}s", tt.round()));
            }
            tt += step;
        }
        // Timeline end and playhead.
        let ex = time_to_x(duration);
        dl.add_line(Vec2::new(ex, o.y + RULER_H), Vec2::new(ex, o1.y), gui::rgba(220, 160, 60, 90), 1.0);
        let px = time_to_x(s.time);
        let red = gui::rgba(255, 80, 80, 255);
        dl.add_line(Vec2::new(px, o.y), Vec2::new(px, o1.y), red, 1.5);
        dl.add_triangle_filled(Vec2::new(px - 6.0, o.y), Vec2::new(px + 6.0, o.y), Vec2::new(px, o.y + 8.0), red);

        // ---- interaction
        if hit_part == 2 || hit_part == 3 || matches!(s.drag_kind, Drag::TrimL | Drag::TrimR) {
            dl.set_cursor(Cursor::ResizeHorizontal);
        }
        if hit_clip >= 0 {
            let c = &tracks[hit_track as usize]["clips"][hit_clip as usize];
            let st = jf(c, "start", 0.0);
            dl.set_tooltip(&format!("{}  ({:.2} s - {:.2} s)", js(c, "name", "Clip"), st, st + jf(c, "duration", 1.0)));
        }
        if dl.clicked(0) {
            if m.y < o.y + RULER_H {
                s.drag_kind = Drag::Scrub;
            } else if hit_track >= 0 {
                s.sel_track = hit_track;
                s.sel_clip = hit_clip;
                s.sel_marker = hit_marker;
                s.drag_item = if hit_marker >= 0 { hit_marker } else { hit_clip };
                s.drag_track = hit_track;
                s.drag_mouse = m.x;
                if hit_marker >= 0 {
                    s.drag_kind = Drag::Marker;
                } else if hit_clip >= 0 {
                    s.drag_start = jf(&tracks[hit_track as usize]["clips"][hit_clip as usize], "start", 0.0);
                    s.drag_kind = match hit_part {
                        2 => Drag::TrimL,
                        3 => Drag::TrimR,
                        _ => Drag::Move,
                    };
                }
            } else {
                s.sel_track = -1;
                s.sel_clip = -1;
                s.sel_marker = -1;
            }
        }
        if dl.clicked(1) && hit_track >= 0 {
            s.ctx_track = hit_track;
            s.add_time = snap_time(x_to_time(m.x), fps, s.snap);
            menu::open_popup("##lanectx");
        }
        if s.drag_kind != Drag::None && s.drag_kind != Drag::Pan {
            let valid = s.drag_kind == Drag::Scrub || (s.drag_track >= 0 && (s.drag_track as usize) < tracks.len());
            if !dl.down(0) || !valid {
                s.drag_kind = Drag::None;
            } else if s.drag_kind == Drag::Scrub {
                s.time = snap_time(x_to_time(m.x), fps, snap_on);
                if has_dir && edit_mode {
                    // Scrubbing previews.
                    let t = s.time;
                    self.timeline_preview_at(t, false);
                }
            } else if dl.dragging(0, 1.0) {
                let (kind, item, drag_start, drag_mouse) = (s.drag_kind, s.drag_item, s.drag_start, s.drag_mouse);
                let tr = &mut arr(&mut s.doc, "tracks")[s.drag_track as usize];
                let locked = jb(tr, "locked", false);
                let list = arr(tr, if kind == Drag::Marker { "markers" } else { "clips" });
                if item >= 0 && (item as usize) < list.len() {
                    let c = &mut list[item as usize];
                    let (cs, cd) = (jf(c, "start", 0.0), jf(c, "duration", 1.0));
                    match kind {
                        Drag::Marker => c["time"] = json!(snap_time(x_to_time(m.x), fps, snap_on)),
                        Drag::Move => {
                            if !locked {
                                let t = drag_start + ((m.x - drag_mouse) / pps) as f64;
                                c["start"] = json!(snap_time(t, fps, snap_on));
                            }
                        }
                        Drag::TrimL => {
                            let ns = snap_time(x_to_time(m.x), fps, snap_on).min(cs + cd - 1.0 / fps);
                            c["clipIn"] = json!((jf(c, "clipIn", 0.0) + (ns - cs) * jf(c, "speed", 1.0)).max(0.0));
                            c["duration"] = json!(cd + (cs - ns));
                            c["start"] = json!(ns);
                        }
                        Drag::TrimR => {
                            c["duration"] = json!((1.0 / fps).max(snap_time(x_to_time(m.x), fps, snap_on) - cs));
                        }
                        _ => {}
                    }
                    self.timeline_window.dragging = true;
                }
            }
        }
        // Assets dropped on a lane become clips (Animation and Audio tracks).
        let drop = dl.dropped().clone();
        if drop.get("type").and_then(Json::as_str) == Some("asset") && hit_track >= 0 {
            let path = js(&drop, "path", "");
            let start = snap_time(x_to_time(m.x), fps, self.timeline_window.snap);
            let ty = js(&tracks[hit_track as usize], "type", "Animation");
            if let Some(clip) = self.timeline_clip_for_asset(&ty, &path, start) {
                arr(&mut arr(&mut self.timeline_window.doc, "tracks")[hit_track as usize], "clips").push(clip);
                changed = true;
            }
        }
        let s = &mut self.timeline_window;
        if dl.focused
            && edit_mode
            && dl.key_pressed(Key::Delete)
            && s.sel_track >= 0
            && (s.sel_track as usize) < tracks.len()
        {
            let (sc, sm) = (s.sel_clip, s.sel_marker);
            let tr = &mut arr(&mut s.doc, "tracks")[s.sel_track as usize];
            if sc >= 0 && (sc as usize) < len_of(tr, "clips") {
                arr(tr, "clips").remove(sc as usize);
                s.sel_clip = -1;
                changed = true;
            } else if sm >= 0 && (sm as usize) < len_of(tr, "markers") {
                arr(tr, "markers").remove(sm as usize);
                s.sel_marker = -1;
                changed = true;
            }
        }
        // Lane context menu.
        if menu::begin_popup("##lanectx") {
            changed |= self.timeline_lane_menu();
            menu::end_popup();
        }
        let s = &mut self.timeline_window;
        if s.dragging && !dl.down(0) {
            s.dragging = false;
            changed = true;
        }
        changed
    }

    /// A clip for an asset dropped on (or picked for) a track of type `ty`: None when the asset does not fit.
    fn timeline_clip_for_asset(&mut self, ty: &str, path: &str, start: f64) -> Option<Json> {
        use zengine_assets::AssetType;
        let rec = self.db().find_by_path(path).cloned()?;
        let fits = (ty == "Animation" && rec.asset_type == AssetType::Animation)
            || (ty == "Audio" && rec.asset_type == AssetType::Audio);
        if !fits {
            return None;
        }
        let guid = rec.guid.to_string();
        let mut len = 1.0f64;
        if rec.asset_type == AssetType::Animation
            && let Some(c) = zengine_anim::load_clip(&mut self.db(), &guid)
        {
            len = c.length.max(0.1) as f64;
        }
        let name = std::path::Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        Some(json!({"start": start, "duration": len, "asset": guid, "name": name}))
    }

    /// The lane context menu's items (menu code): true when a clip or marker was added.
    fn timeline_lane_menu(&mut self) -> bool {
        let s = &self.timeline_window;
        let ti = s.ctx_track;
        if ti < 0 || ti as usize >= len_of(&s.doc, "tracks") {
            return false;
        }
        let at = s.add_time;
        let ty = js(&s.doc["tracks"][ti as usize], "type", "Animation");
        let mut add: Option<(&str, Json)> = None;
        if ty == "Signal" {
            if menu::menu_item("Add Marker", None, false, true) {
                add = Some(("markers", json!({"time": at, "name": "Signal", "method": ""})));
            }
        } else if ty == "Animation" || ty == "Audio" {
            let want =
                if ty == "Animation" { zengine_assets::AssetType::Animation } else { zengine_assets::AssetType::Audio };
            menu::caption("Add clip:");
            let paths: Vec<String> =
                self.db().all().iter().filter(|r| r.asset_type == want).map(|r| r.path.clone()).collect();
            for p in paths {
                if menu::menu_item(&p, None, false, true) {
                    add = self.timeline_clip_for_asset(&ty, &p, at).map(|c| ("clips", c));
                }
            }
        } else if menu::menu_item("Add Clip", None, false, true) {
            let name = if ty == "Activation" { "Active".to_string() } else { ty.clone() };
            add = Some(("clips", json!({"start": at, "duration": 1.0, "name": name, "data": {}})));
        }
        let Some((list, item)) = add else { return false };
        arr(&mut arr(&mut self.timeline_window.doc, "tracks")[ti as usize], list).push(item);
        true
    }

    pub fn timeline_test_command(&mut self, c: &str) -> bool {
        if let Some(t) = c.strip_prefix("timeline-time:") {
            self.show.timeline = true;
            self.timeline_window.time = t.trim().parse().unwrap_or(0.0);
            let t = self.timeline_window.time;
            self.timeline_preview_at(t, false);
            return true;
        }
        if let Some(a) = c.strip_prefix("timeline-select:") {
            // timeline-select:<track index> <clip index>
            let v: Vec<i32> = a.split_whitespace().map_while(|x| x.parse().ok()).collect();
            if let Some(t) = v.first() {
                self.timeline_window.sel_track = *t;
            }
            if let Some(c) = v.get(1) {
                self.timeline_window.sel_clip = *c;
            }
            self.timeline_window.sel_marker = -1;
            return true;
        }
        if c == "timeline-stop" {
            self.stop_timeline_preview();
            return true;
        }
        false
    }
}

/// Track helpers for the toolkit panels.
impl EditorApp {
    /// Track `ti` of the document (None when it is gone).
    pub fn timeline_track(&mut self, ti: usize) -> Option<&mut Json> {
        self.timeline_window.doc.get_mut("tracks")?.as_array_mut()?.get_mut(ti)
    }

    /// Item `i` of a track's "clips" or "markers".
    pub fn timeline_item(&mut self, ti: usize, list: &str, i: usize) -> Option<&mut Json> {
        self.timeline_track(ti)?.get_mut(list)?.as_array_mut()?.get_mut(i)
    }

    /// Removes item `i` of a track's list.
    pub fn timeline_remove_item(&mut self, ti: usize, list: &str, i: usize) {
        if let Some(l) = self.timeline_track(ti).and_then(|t| t.get_mut(list)).and_then(Json::as_array_mut)
            && i < l.len()
        {
            l.remove(i);
        }
    }

    /// A new track id (above every id in use).
    pub fn timeline_next_track_id(&self) -> i64 {
        let mut id = 1;
        for t in self.timeline_window.doc.get("tracks").and_then(Json::as_array).into_iter().flatten() {
            id = id.max(ji(t, "id", 0) + 1);
        }
        id
    }
}
