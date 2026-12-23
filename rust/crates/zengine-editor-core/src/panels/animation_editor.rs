//! Animation & Animator editor state and forwarding hooks (implementation in `zengine-editor-graphs`).

use std::collections::HashMap;
use std::sync::Arc;

use zengine_anim::{AnimationClip, AnimationEvent, AnimatorController, Keyframe};
use zengine_core::Json;
use zengine_math::Vec2;
use zengine_scene::ObjectId;

use crate::app::EditorApp;
use crate::panels::canvas_uitk::Canvas;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Drag {
    #[default]
    None,
    Scrub,
    Key,
    Pan,
}

/// An object's state before the preview posed it: active flag and (component id, properties).
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub active: bool,
    pub props: Vec<(ObjectId, Json)>,
    /// The Transform (local position, rotation, scale; not a component here).
    pub transform: (zengine_math::Vec3, zengine_math::Quat, zengine_math::Vec3),
}

/// C++ `AnimEdit` (+ `animAddProperty_`).
pub struct State {
    pub clip_ref: String,
    pub clip: Option<AnimationClip>,
    /// Cached `Arc<AnimationClip>` reused across preview frames until the clip is edited.
    pub cached_clip: Option<Arc<AnimationClip>>,
    /// Cached panel `structure_version` for `"Animation Toolbar"` and `"Animation Properties"` focusable sync.
    pub focusable_ver: [u64; 2],
    pub root_id: ObjectId,
    pub time: f32,
    pub playing: bool,
    pub preview: bool,
    pub record: bool,
    pub curves: bool,
    pub zoom: f32,
    pub scroll: f32,
    pub sel_binding: i32,
    pub sel_key: i32,
    pub drag: Drag,
    pub clip_dirty: bool,
    pub applied_time: f32,
    pub need_pose: bool,
    pub baseline_valid: bool,
    pub baseline: HashMap<String, f32>,
    pub originals: HashMap<ObjectId, Snapshot>,
    pub ctl_ref: String,
    pub ctl: Option<AnimatorController>,
    pub sel_state: i32,
    pub sel_transition: i32,
    pub layer: i32,
    pub sel_event: i32,
    pub link_from: i32,
    pub pan: Vec2,
    pub drag_state: i32,
    pub ctx_mouse: Vec2,
    pub ctl_dirty: bool,
    pub add_property: bool,
    pub sheet: Canvas,
    pub graph: Canvas,
    pub scratch_f: f32,
    pub scratch_i: i32,
    pub scratch_s: String,
}

impl Default for State {
    fn default() -> Self {
        Self {
            clip_ref: String::new(),
            clip: None,
            cached_clip: None,
            focusable_ver: [u64::MAX; 2],
            root_id: 0,
            time: 0.0,
            playing: false,
            preview: false,
            record: false,
            curves: false,
            zoom: 180.0,
            scroll: -0.1,
            sel_binding: -1,
            sel_key: -1,
            drag: Drag::None,
            clip_dirty: false,
            applied_time: -1.0,
            need_pose: true,
            baseline_valid: false,
            baseline: HashMap::new(),
            originals: HashMap::new(),
            ctl_ref: String::new(),
            ctl: None,
            sel_state: -1,
            sel_transition: -1,
            layer: 0,
            sel_event: -1,
            link_from: -2,
            pan: Vec2::new(40.0, 40.0),
            drag_state: -1,
            ctx_mouse: Vec2::default(),
            ctl_dirty: false,
            add_property: false,
            sheet: Canvas::new("Animation Dope Sheet"),
            graph: Canvas::new("Animator Graph"),
            scratch_f: 0.0,
            scratch_i: 0,
            scratch_s: String::new(),
        }
    }
}

impl State {
    pub fn event_valid(&self) -> bool {
        self.clip.as_ref().is_some_and(|c| self.sel_event >= 0 && (self.sel_event as usize) < c.events.len())
    }
    pub fn key_valid(&self) -> bool {
        let Some(c) = &self.clip else { return false };
        self.sel_binding >= 0
            && (self.sel_binding as usize) < c.bindings.len()
            && self.sel_key >= 0
            && (self.sel_key as usize) < c.bindings[self.sel_binding as usize].curve.keys.len()
    }
    pub fn selected_key(&mut self) -> Option<&mut Keyframe> {
        if !self.key_valid() {
            return None;
        }
        let (b, k) = (self.sel_binding as usize, self.sel_key as usize);
        self.clip.as_mut().map(|c| &mut c.bindings[b].curve.keys[k])
    }
    pub fn selected_event(&mut self) -> Option<&mut AnimationEvent> {
        if !self.event_valid() {
            return None;
        }
        let i = self.sel_event as usize;
        self.clip.as_mut().map(|c| &mut c.events[i])
    }
}

impl EditorApp {
    pub fn open_clip_in_editor(&mut self, path: &str) {
        (crate::hooks::get().graphs.open_clip_in_editor)(self, path);
    }
    pub fn open_controller_in_editor(&mut self, path: &str) {
        (crate::hooks::get().graphs.open_controller_in_editor)(self, path);
    }
    pub fn animation_automation(&mut self, c: &str) -> bool {
        (crate::hooks::get().graphs.animation_automation)(self, c)
    }
    pub fn stop_animation_preview(&mut self) {
        (crate::hooks::get().graphs.stop_animation_preview)(self);
    }
    pub fn animation_preview_playing(&self) -> bool {
        (crate::hooks::get().graphs.animation_preview_playing)(self)
    }
    pub fn update_animation_preview(&mut self) {
        (crate::hooks::get().graphs.update_animation_preview)(self);
    }
    pub fn draw_animation_window(&mut self) {
        (crate::hooks::get().graphs.draw_animation_window)(self);
    }
    pub fn draw_animator_window(&mut self) {
        (crate::hooks::get().graphs.draw_animator_window)(self);
    }
}
