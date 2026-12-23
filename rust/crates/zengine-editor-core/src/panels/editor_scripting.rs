//! Editor scripting state, HandleCanvas trait and forwarding hooks (implementation in `zengine-editor-scripting`).

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use zengine_core::Json;
use zengine_math::{Mat4, Vec2};
use zengine_scene::ObjectId;
use zengine_ui::uitk::Element;

use crate::app::EditorApp;
use crate::gui::{self, Col32};

/// A custom tool (`[EditorTool]` class).
#[derive(Clone, Debug, Default)]
pub struct CustomTool {
    pub type_name: String,
    pub name: String,
    pub target: String,
}

/// Scene view gizmo switches (the Gizmos menu), saved in `Library/GizmoSettings.json`.
#[derive(Clone, Debug, PartialEq)]
pub struct GizmoCategories {
    pub cameras: bool,
    pub lights: bool,
    pub colliders: bool,
    pub audio: bool,
    pub scripts: bool,
    pub hidden_scripts: BTreeSet<String>,
}

impl Default for GizmoCategories {
    fn default() -> Self {
        Self {
            cameras: true,
            lights: true,
            colliders: true,
            audio: true,
            scripts: true,
            hidden_scripts: BTreeSet::new(),
        }
    }
}

/// An open EditorWindow (from the managed "editorTick" reply).
#[derive(Clone, Debug, Default)]
pub struct ScriptWindow {
    pub id: i32,
    pub index: i32,
    pub title: String,
    pub type_name: String,
    pub min_w: f32,
    pub min_h: f32,
    pub focus: bool,
    pub rect: Option<[f32; 4]>,
}

impl ScriptWindow {
    pub fn window_name(&self) -> String {
        format!("{}###ew_{}_{}", self.title, self.type_name, self.index)
    }
}

pub struct State {
    pub custom_tools: Vec<CustomTool>,
    pub custom_tools_gen: i32,
    pub script_menus_gen: i32,
    pub script_extras_gen: i32,
    pub script_settings: Json,
    pub script_windows: Vec<ScriptWindow>,
    pub gizmo_cats: GizmoCategories,
    pub gizmo_types: Vec<String>,
    pub gizmo_types_set: zengine_core::FastSet<String>,
    pub gizmo_types_gen: i32,
    pub game_gizmos: bool,
    pub scene_gui_idle: bool,
    pub scene_gui_skipped: i32,
    pub scene_gui_gen: i32,
    pub managed_inspector: HashMap<String, bool>,
    pub managed_inspector_multi: HashMap<String, bool>,
    pub managed_inspector_gen: i32,
    pub last_selection_hash: u64,
    pub last_object_count: usize,
    pub last_asset_count: usize,
    /// `Some(false)` when managed `EditorHost.Tick` confirmed `Progress.HasItems == false`, avoiding per-frame
    /// `progressList` JSON calls.
    pub script_progress_active: Option<bool>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            custom_tools: Vec::new(),
            custom_tools_gen: -1,
            script_menus_gen: -1,
            script_extras_gen: -1,
            script_settings: Json::Array(Vec::new()),
            script_windows: Vec::new(),
            gizmo_cats: GizmoCategories::default(),
            gizmo_types: Vec::new(),
            gizmo_types_set: zengine_core::FastSet::default(),
            gizmo_types_gen: -1,
            game_gizmos: false,
            scene_gui_idle: false,
            scene_gui_skipped: 0,
            scene_gui_gen: -1,
            managed_inspector: HashMap::new(),
            managed_inspector_multi: HashMap::new(),
            managed_inspector_gen: -1,
            last_selection_hash: 0,
            last_object_count: 0,
            last_asset_count: 0,
            script_progress_active: None,
        }
    }
}

/// The canvas input of this frame (screen coordinates), as the handles see it.
#[derive(Clone, Copy, Debug, Default)]
pub struct CanvasInput {
    pub mouse: Vec2,
    pub mouse_delta: Vec2,
    pub clicked: [bool; 3],
    pub released: [bool; 3],
    pub down: [bool; 3],
    pub dragging: bool,
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

/// What the Scene view's canvas offers the script handles.
pub trait HandleCanvas {
    fn input(&self) -> CanvasInput;
    fn add_line(&mut self, a: Vec2, b: Vec2, col: Col32, thickness: f32);
    fn add_triangle_filled(&mut self, a: Vec2, b: Vec2, c: Vec2, col: Col32);
    fn add_rect(&mut self, a: Vec2, b: Vec2, col: Col32, thickness: f32);
    fn add_rect_filled(&mut self, a: Vec2, b: Vec2, col: Col32);
    fn add_circle(&mut self, c: Vec2, r: f32, col: Col32, thickness: f32);
    fn add_circle_filled(&mut self, c: Vec2, r: f32, col: Col32);
    fn add_text(&mut self, p: Vec2, col: Col32, text: &str);
    fn push_clip_rect(&mut self, a: Vec2, b: Vec2);
    fn pop_clip_rect(&mut self);
    fn gui_root(&self) -> Option<Element>;
    fn origin(&self) -> Vec2;
    fn panel_scale(&self) -> f32;
}

/// A shape recorded by the handles.
#[derive(Clone, Debug, PartialEq)]
pub enum HandleDraw {
    Line(Vec2, Vec2, Col32, f32),
    Triangle(Vec2, Vec2, Vec2, Col32),
    Rect(Vec2, Vec2, Col32, f32),
    RectFilled(Vec2, Vec2, Col32),
    Circle(Vec2, f32, Col32, f32),
    CircleFilled(Vec2, f32, Col32),
    Text(Vec2, Col32, String),
}

/// A canvas that only records (tests, offscreen use).
#[derive(Default)]
pub struct RecordingCanvas {
    pub input: CanvasInput,
    pub draws: Vec<HandleDraw>,
    pub root: Option<Element>,
    pub clip_depth: i32,
}

impl HandleCanvas for RecordingCanvas {
    fn input(&self) -> CanvasInput {
        self.input
    }
    fn add_line(&mut self, a: Vec2, b: Vec2, col: Col32, thickness: f32) {
        self.draws.push(HandleDraw::Line(a, b, col, thickness));
    }
    fn add_triangle_filled(&mut self, a: Vec2, b: Vec2, c: Vec2, col: Col32) {
        self.draws.push(HandleDraw::Triangle(a, b, c, col));
    }
    fn add_rect(&mut self, a: Vec2, b: Vec2, col: Col32, thickness: f32) {
        self.draws.push(HandleDraw::Rect(a, b, col, thickness));
    }
    fn add_rect_filled(&mut self, a: Vec2, b: Vec2, col: Col32) {
        self.draws.push(HandleDraw::RectFilled(a, b, col));
    }
    fn add_circle(&mut self, c: Vec2, r: f32, col: Col32, thickness: f32) {
        self.draws.push(HandleDraw::Circle(c, r, col, thickness));
    }
    fn add_circle_filled(&mut self, c: Vec2, r: f32, col: Col32) {
        self.draws.push(HandleDraw::CircleFilled(c, r, col));
    }
    fn add_text(&mut self, p: Vec2, col: Col32, text: &str) {
        self.draws.push(HandleDraw::Text(p, col, text.into()));
    }
    fn push_clip_rect(&mut self, _a: Vec2, _b: Vec2) {
        self.clip_depth += 1;
    }
    fn pop_clip_rect(&mut self) {
        self.clip_depth -= 1;
    }
    fn gui_root(&self) -> Option<Element> {
        self.root
    }
    fn origin(&self) -> Vec2 {
        Vec2::default()
    }
    fn panel_scale(&self) -> f32 {
        1.0
    }
}

impl HandleCanvas for crate::panels::canvas_uitk::Canvas {
    fn input(&self) -> CanvasInput {
        CanvasInput {
            mouse: self.mouse,
            mouse_delta: self.mouse_delta,
            clicked: self.clicked_buttons(),
            released: self.released_buttons(),
            down: self.down_buttons(),
            dragging: self.dragging(0, 6.0),
            shift: self.shift,
            ctrl: self.ctrl,
            alt: self.alt,
        }
    }
    fn add_line(&mut self, a: Vec2, b: Vec2, col: gui::Col32, thickness: f32) {
        Self::add_line(self, a, b, col, thickness);
    }
    fn add_triangle_filled(&mut self, a: Vec2, b: Vec2, c: Vec2, col: gui::Col32) {
        Self::add_triangle_filled(self, a, b, c, col);
    }
    fn add_rect(&mut self, a: Vec2, b: Vec2, col: gui::Col32, thickness: f32) {
        Self::add_rect(self, a, b, col, 0.0, thickness);
    }
    fn add_rect_filled(&mut self, a: Vec2, b: Vec2, col: gui::Col32) {
        Self::add_rect_filled(self, a, b, col, 0.0);
    }
    fn add_circle(&mut self, c: Vec2, r: f32, col: gui::Col32, thickness: f32) {
        Self::add_circle(self, c, r, col, thickness);
    }
    fn add_circle_filled(&mut self, c: Vec2, r: f32, col: gui::Col32) {
        Self::add_circle_filled(self, c, r, col);
    }
    fn add_text(&mut self, p: Vec2, col: gui::Col32, text: &str) {
        Self::add_text(self, p, col, text);
    }
    fn push_clip_rect(&mut self, a: Vec2, b: Vec2) {
        Self::push_clip_rect(self, a, b);
    }
    fn pop_clip_rect(&mut self) {
        Self::pop_clip_rect(self);
    }
    fn gui_root(&self) -> Option<Element> {
        Self::gui_root(self)
    }
    fn origin(&self) -> Vec2 {
        Self::origin_pos(self)
    }
    fn panel_scale(&self) -> f32 {
        Self::panel_scale(self)
    }
}

impl EditorApp {
    pub fn install_editor_hooks(&mut self) {
        (crate::hooks::get().scripting.install_editor_hooks)(self);
    }
    pub fn sync_service_mirror(&self) {
        (crate::hooks::get().scripting.sync_service_mirror)(self);
    }
    pub fn script_call(&mut self, cmd: &Json) -> Json {
        (crate::hooks::get().scripting.script_call)(self, cmd)
    }
    pub fn refresh_script_menus(&mut self) {
        (crate::hooks::get().scripting.refresh_script_menus)(self);
    }
    pub fn invoke_script_menu(&mut self, path: &str, context_component: u32) -> bool {
        (crate::hooks::get().scripting.invoke_script_menu)(self, path, context_component)
    }
    pub fn draw_script_menu_items(&mut self, prefix: &str, context_component: u32, separator_first: bool) -> bool {
        (crate::hooks::get().scripting.draw_script_menu_items)(self, prefix, context_component, separator_first)
    }
    pub fn draw_script_top_menus(&mut self) {
        (crate::hooks::get().scripting.draw_script_top_menus)(self);
    }
    pub fn run_pending_script_menus(&mut self) {
        (crate::hooks::get().scripting.run_pending_script_menus)(self);
    }
    pub fn update_script_windows(&mut self) {
        (crate::hooks::get().scripting.update_script_windows)(self);
    }
    pub fn draw_script_window_menu(&mut self) {
        (crate::hooks::get().scripting.draw_script_window_menu)(self);
    }
    pub fn save_script_windows(&mut self) {
        (crate::hooks::get().scripting.save_script_windows)(self);
    }
    pub fn restore_script_windows(&mut self) {
        (crate::hooks::get().scripting.restore_script_windows)(self);
    }
    pub fn refresh_script_extras(&mut self) {
        (crate::hooks::get().scripting.refresh_script_extras)(self);
    }
    pub fn refresh_custom_tools(&mut self) {
        (crate::hooks::get().scripting.refresh_custom_tools)(self);
    }
    pub fn custom_tool_available(&self, type_name: &str) -> bool {
        (crate::hooks::get().scripting.custom_tool_available)(self, type_name)
    }
    pub fn set_custom_tool(&mut self, type_name: &str) {
        (crate::hooks::get().scripting.set_custom_tool)(self, type_name);
    }
    pub fn update_script_gizmos(&mut self) {
        (crate::hooks::get().scripting.update_script_gizmos)(self);
    }
    pub fn draw_gizmo_menu(&mut self) {
        (crate::hooks::get().scripting.draw_gizmo_menu)(self);
    }
    pub fn load_gizmo_settings(&mut self) {
        (crate::hooks::get().scripting.load_gizmo_settings)(self);
    }
    pub fn gizmo_settings_json(&self) -> Json {
        (crate::hooks::get().scripting.gizmo_settings_json)(self)
    }
    pub fn save_gizmo_settings(&mut self) {
        (crate::hooks::get().scripting.save_gizmo_settings)(self);
    }
    pub fn run_execute_method_batch(&mut self, project: &Path) -> i32 {
        (crate::hooks::get().scripting.run_execute_method_batch)(self, project)
    }
    pub fn execute_method(&mut self, method: &str) -> i32 {
        (crate::hooks::get().scripting.execute_method)(self, method)
    }
    pub fn has_managed_inspector(&mut self, script_type: &str) -> bool {
        (crate::hooks::get().scripting.has_managed_inspector)(self, script_type)
    }
    pub fn draw_managed_inspector(&mut self, script: ObjectId) {
        (crate::hooks::get().scripting.draw_managed_inspector)(self, script);
    }
    pub fn apply_script_changes(&mut self, changes: &Json) {
        (crate::hooks::get().scripting.apply_script_changes)(self, changes);
    }
    pub fn begin_script_gui_pass(&mut self) {
        (crate::hooks::get().scripting.begin_script_gui_pass)(self);
    }
    pub fn end_script_gui_pass(&mut self) {
        (crate::hooks::get().scripting.end_script_gui_pass)(self);
    }
    pub fn draw_scene_handles(
        &mut self,
        view: &mut dyn HandleCanvas,
        img_min: Vec2,
        w: i32,
        h: i32,
        view_proj: Mat4,
        builtin_hot: bool,
    ) -> bool {
        (crate::hooks::get().scripting.draw_scene_handles)(self, view, img_min, w, h, view_proj, builtin_hot)
    }
}
