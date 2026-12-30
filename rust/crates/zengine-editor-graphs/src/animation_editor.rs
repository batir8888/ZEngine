//! The Animation (dope sheet / curves, recording, preview, events) and Animator (state machine graph, parameters,
//! layers, state and transition details) windows (C++ `AnimationEditor.cpp`).
//!
//! The Animation window is a toolkit strip ("Animation Toolbar": clip, preview, record, play, time, events, the
//! selected key), the property list ("Animation Properties") and the dope sheet / curve [`Canvas`]. The Animator
//! window is a toolbar strip, the layers and parameters panel, the state graph [`Canvas`] and the details panel.
//! Clips and controllers are edited as copies and saved to their assets when an edit ends.
//!
//! Automation ([`EditorApp::animation_automation`], the C++ `AnimationAutomation` test-driver commands):
//! `"open-clip:<path>"`, `"open-controller:<path>"`, "anim-preview", "anim-record", "anim-play", "anim-curves",
//! `"anim-time:<seconds>"`, `"anim-select:<binding>:<key>"`, and the general ones the C++ editor kept here:
//! `"ui-create:<kind>"`, "create-terrain", "create-particles", `"window:<name>"`, `"multi:A,B,C"`,
//! `"prefab-create:<object>"`, `"prefab-instantiate:<path>"`, `"focus:<window>"`, "sync-solution",
//! `"set-pos:<object>:x,y,z"`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use zengine_anim::{
    AnimCondition, AnimLayer, AnimParam, AnimState, AnimTransition, AnimationClip, AnimationEvent, AnimatorController,
    BlendChild, KeyMode, animation_path_of, blend_weights, collect_animatable, resolve_animation_path,
};
use zengine_assets::AssetType;
use zengine_core::{ObjectId, files, log_info};
use zengine_engine::PlayState;
use zengine_math::{Quat, Vec2, Vec3};
use zengine_scene::components::{Animator, ParticleSystem, Terrain};
use zengine_ui::uitk::{EventType, Key, Label, MenuItem, StyleSheet, VisualElement};

use crate::timeline_uitk::json_vector_field;
use zengine_editor_core::app::EditorApp;
use zengine_editor_core::component_ops::{component_props, set_component_props};
use zengine_editor_core::form::{Form, row_index};
use zengine_editor_core::gui;
use zengine_editor_core::menu;
use zengine_editor_core::panels::canvas_uitk::Canvas;
use zengine_editor_core::theme;

/// Row height of the property list and the dope sheet rows next to it (they line up).
const ROW_H: f32 = 20.0;
const KEY_MODES: [&str; 3] = ["Smooth", "Linear", "Constant"];
const PARAM_TYPE_NAMES: [&str; 4] = ["Float", "Int", "Bool", "Trigger"];
const COND_NAMES: [&str; 6] = ["If", "IfNot", "Greater", "Less", "Equals", "NotEqual"];

pub use zengine_editor_core::panels::animation_editor::{Drag, Snapshot, State};

fn key_for(go: ObjectId, comp: &str, prop: &str) -> String {
    format!("{go}|{comp}|{prop}")
}

fn key_mode(m: i32) -> KeyMode {
    match m {
        1 => KeyMode::Linear,
        2 => KeyMode::Constant,
        _ => KeyMode::Smooth,
    }
}

/// printf `%.<prec>g`.
pub fn fmt_g(v: f64, prec: usize) -> String {
    let p = prec.max(1);
    if v == 0.0 || !v.is_finite() {
        return if v.is_finite() { "0".into() } else { format!("{v}") };
    }
    let e = format!("{:.*e}", p - 1, v);
    let (mant, exp) = e.split_once('e').unwrap_or((&e, "0"));
    let x: i32 = exp.parse().unwrap_or(0);
    let trim = |s: &str| {
        if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s.to_string() }
    };
    if x < -4 || x >= p as i32 {
        format!("{}e{}{:02}", trim(mant), if x < 0 { '-' } else { '+' }, x.abs())
    } else {
        trim(&format!("{:.*}", (p as i32 - 1 - x).max(0) as usize, v))
    }
}

fn stem(path: &str) -> String {
    std::path::Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The object and its descendants (depth first).
fn subtree(scene: &zengine_scene::Scene, root: ObjectId) -> Vec<ObjectId> {
    let mut out = vec![root];
    let mut i = 0;
    while i < out.len() {
        let kids = scene.transform(out[i]).children().to_vec();
        out.splice(i + 1..i + 1, kids);
        i += 1;
    }
    out
}

pub(crate) trait AnimationEditorExt {
    fn open_clip_in_editor(&mut self, path: &str);
    fn open_controller_in_editor(&mut self, path: &str);
    fn animation_automation(&mut self, c: &str) -> bool;
    fn stop_animation_preview(&mut self);
    fn animation_preview_playing(&self) -> bool;
    fn update_animation_preview(&mut self);
    fn draw_animation_window(&mut self);
    fn draw_animation_content(&mut self);
    fn animation_add_property_menu(&mut self, root: ObjectId);
    fn draw_dope_sheet(&mut self, dl: &mut Canvas);
    fn draw_animator_window(&mut self);
    fn draw_animator_content(&mut self);
    fn draw_animator_graph(&mut self, dl: &mut Canvas, live: Option<&(String, f32)>) -> bool;
    fn build_animation_toolbar_ui(&mut self, f: &mut Form<EditorApp>);
    fn new_animation_clip_asset(&mut self, name: &str) -> String;
    fn build_animation_properties_ui(&mut self, f: &mut Form<EditorApp>);
    fn build_animator_toolbar_ui(&mut self, f: &mut Form<EditorApp>);
    fn build_animator_params_ui(&mut self, f: &mut Form<EditorApp>);
    fn build_animator_layers_block(&mut self, b: &mut Form<EditorApp>);
    fn build_animator_params_block(&mut self, b: &mut Form<EditorApp>);
    fn build_animator_details_ui(&mut self, f: &mut Form<EditorApp>);
    fn build_animator_details_block(&mut self, b: &mut Form<EditorApp>);
}

// ------------------------------------------------------------------ Animation window on UI Toolkit

const ANIM_USS: &str = r#"
.an { flex-direction: column; flex-grow: 1; background-color: var(--bg-header); padding: 0 4px; }
.an-row { flex-direction: row; align-items: center; height: 30px; flex-shrink: 0; }
.an-row .unity-button { min-height: 18px; margin: 0 2px; padding: 0 8px; flex-shrink: 0; }
.an-row .unity-toggle { margin: 0 6px 0 2px; flex-shrink: 0; flex-grow: 0; }
.an-row .unity-toggle .unity-toggle__input { flex-grow: 0; }
.an-row > .unity-base-field { flex-grow: 0; flex-shrink: 0; margin: 0 3px; }
.an-row .unity-base-field > .unity-base-field__label { width: auto; min-width: 0; max-width: none; padding-right: 3px; flex-shrink: 0; }
.an-num { width: 74px; }
.an-text { width: 150px; }
.an-record--on { background-color: var(--danger); }
.an-chip { min-height: 18px; padding: 0 6px; margin: 0 2px; background-color: var(--bg-raised); border-radius: 3px; }
.an-chip--on { background-color: var(--selection); }
.an-dim { color: var(--text-muted); padding: 0 4px; }
.an-warn { color: var(--warn); padding: 0 4px; }
.an-props { flex-grow: 1; background-color: var(--bg-chrome); border-right-width: 1px; border-color: var(--line); }
.an-prop { flex-direction: row; align-items: center; flex-grow: 1; }
.an-prop__name { flex-grow: 1; flex-shrink: 1; padding: 0 4px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.an-prop__name--missing { color: var(--error); }
.an-prop__value { width: 60px; flex-shrink: 0; color: var(--text-muted); -unity-text-align: middle-right; padding-right: 6px; }
.an-props > .unity-list-view { flex-grow: 1; flex-shrink: 1; min-height: 40px; }
.an-props > .ed-note { flex-shrink: 0; padding: 2px 6px; }
.an-props .an-wide { min-height: 20px; margin: 3px 6px; flex-shrink: 0; }
.an-details { flex-grow: 0; flex-shrink: 1; min-height: 72px; max-height: 60%; border-top-width: 1px; border-color: var(--line); background-color: var(--bg-sunken); }
.an-details .ed-row { min-height: 0; }
.an-head { flex-direction: row; align-items: center; height: 24px; padding: 0 4px 0 6px; flex-shrink: 0; }
.an-head .unity-button { min-height: 18px; margin: 0; padding: 0 8px; }
.an-head__title { -unity-font-style: bold; padding: 0; }
.an-event { -unity-text-align: middle-left; margin: 1px 6px; min-height: 20px; flex-shrink: 0; }
.an-fields { padding: 2px 6px 6px 6px; flex-shrink: 0; border-top-width: 1px; border-color: var(--line); }
.an-fields .unity-base-field { margin: 1px 0; }
.an-fields .unity-base-field__label { width: 64px; min-width: 64px; }
.an-details .an-dim { padding: 2px 8px; }
"#;

const ANIMATOR_USS: &str = r#"
.am-panel { flex-grow: 1; background-color: var(--bg-chrome); border-width: 1px; border-color: var(--line); }
.am-head { flex-direction: row; align-items: center; height: 24px; flex-shrink: 0; padding: 0 4px; }
.am-head__title { flex-grow: 1; color: var(--text-muted); padding: 0; }
.am-layer { min-height: 20px; margin: 0 4px; -unity-text-align: middle-left; background-color: rgba(0, 0, 0, 0); border-width: 0; }
.am-layer--on { background-color: var(--selection); }
.am-param { flex-direction: row; align-items: center; flex-shrink: 0; margin: 1px 2px; }
.am-param > .unity-base-field { flex-grow: 1; flex-shrink: 1; margin: 0 2px; min-width: 30px; }
.am-type { width: 44px; color: var(--text-muted); flex-shrink: 0; padding: 0 2px; }
.am-default { margin: 0 2px 4px 6px; }
.am-details .unity-base-field__label { width: 90px; min-width: 60px; }
.am-cond { flex-direction: row; align-items: center; flex-shrink: 0; margin: 1px 0; }
.am-cond > .unity-base-field { flex-grow: 1; flex-shrink: 1; min-width: 40px; margin: 0 2px; }
.am-cond .unity-base-field__label { width: auto; min-width: 0; }
"#;

thread_local! {
    static ANIM_SHEET: Rc<StyleSheet> = StyleSheet::parse(ANIM_USS, "builtin:animation.uss");
    static ANIMATOR_SHEET: Rc<StyleSheet> = StyleSheet::parse(ANIMATOR_USS, "builtin:animator.uss");
}

fn use_anim_styles(f: &Form<EditorApp>) {
    f.root().add_style_sheet(ANIM_SHEET.with(|s| s.clone()));
}
fn use_animator_styles(f: &Form<EditorApp>) {
    f.root().add_style_sheet(ANIMATOR_SHEET.with(|s| s.clone()));
}

fn is_editing(a: &mut EditorApp) -> bool {
    a.engine.state() == PlayState::Edit
}
fn has_root(a: &mut EditorApp) -> bool {
    let r = a.graphs.animation_editor.root_id;
    a.scene().is_alive(r)
}
fn clip_dirty(a: &mut EditorApp) {
    a.graphs.animation_editor.clip_dirty = true;
}
fn key_changed(a: &mut EditorApp) {
    let s = &mut a.graphs.animation_editor;
    if let Some(c) = s.clip.as_mut()
        && let Some(b) = c.bindings.get_mut(s.sel_binding.max(0) as usize)
    {
        b.curve.sort();
        c.recalculate_length();
    }
    s.clip_dirty = true;
    s.need_pose = true;
}

/// Lenses on the selected animation event (a scratch value when there is none).
fn ev_time(a: &mut EditorApp) -> &mut f32 {
    let s = &mut a.graphs.animation_editor;
    if s.event_valid() { &mut s.selected_event().expect("event").time } else { &mut s.scratch_f }
}
fn ev_function(a: &mut EditorApp) -> &mut String {
    let s = &mut a.graphs.animation_editor;
    if s.event_valid() { &mut s.selected_event().expect("event").function } else { &mut s.scratch_s }
}
fn ev_string(a: &mut EditorApp) -> &mut String {
    let s = &mut a.graphs.animation_editor;
    if s.event_valid() { &mut s.selected_event().expect("event").string_parameter } else { &mut s.scratch_s }
}
fn ev_float(a: &mut EditorApp) -> &mut f32 {
    let s = &mut a.graphs.animation_editor;
    if s.event_valid() { &mut s.selected_event().expect("event").float_parameter } else { &mut s.scratch_f }
}
fn ev_int(a: &mut EditorApp) -> &mut i32 {
    let s = &mut a.graphs.animation_editor;
    if s.event_valid() { &mut s.selected_event().expect("event").int_parameter } else { &mut s.scratch_i }
}

type AssetListCache = (u64, Vec<(String, String, String)>);

thread_local! {
    static ANIM_ASSET_CACHE: RefCell<AssetListCache> = const { RefCell::new((u64::MAX, Vec::new())) };
    static CTL_ASSET_CACHE: RefCell<AssetListCache> = const { RefCell::new((u64::MAX, Vec::new())) };
}

fn with_asset_list<R>(a: &EditorApp, t: AssetType, f: impl FnOnce(&[(String, String, String)]) -> R) -> R {
    let cell = match t {
        AssetType::Animation => &ANIM_ASSET_CACHE,
        _ => &CTL_ASSET_CACHE,
    };
    let db = a.db();
    let ver = db.version();
    cell.with(|c| {
        let mut cache = c.borrow_mut();
        if cache.0 != ver {
            cache.0 = ver;
            cache.1 = db
                .all()
                .iter()
                .filter(|r| r.asset_type == t)
                .map(|r| (stem(&r.path), r.path.clone(), r.guid.to_string()))
                .collect();
        }
        drop(db);
        f(&cache.1)
    })
}

// ------------------------------------------------------------------ Animator window on UI Toolkit

fn ctl_dirty(a: &mut EditorApp) {
    a.graphs.animation_editor.ctl_dirty = true;
}

/// Lens on extra layer `layer - 1` (scratch when it is gone).
fn layer_of(a: &mut EditorApp) -> Option<&mut AnimLayer> {
    let s = &mut a.graphs.animation_editor;
    let l = s.layer;
    s.ctl.as_mut()?.layers.get_mut((l - 1).max(0) as usize).filter(|_| l > 0)
}
fn layer_name(a: &mut EditorApp) -> &mut String {
    if layer_of(a).is_some() { &mut layer_of(a).expect("layer").name } else { &mut a.graphs.animation_editor.scratch_s }
}
fn layer_weight(a: &mut EditorApp) -> &mut f32 {
    if layer_of(a).is_some() {
        &mut layer_of(a).expect("layer").weight
    } else {
        &mut a.graphs.animation_editor.scratch_f
    }
}
fn layer_blending(a: &mut EditorApp) -> &mut i32 {
    if layer_of(a).is_some() {
        &mut layer_of(a).expect("layer").blending
    } else {
        &mut a.graphs.animation_editor.scratch_i
    }
}

fn param_of(a: &mut EditorApp, i: usize) -> Option<&mut AnimParam> {
    a.graphs.animation_editor.ctl.as_mut()?.params.get_mut(i)
}
fn transition_of(a: &mut EditorApp, i: usize) -> Option<&mut AnimTransition> {
    a.graphs.animation_editor.ctl.as_mut()?.transitions.get_mut(i)
}
fn condition_of(a: &mut EditorApp, t: usize, i: usize) -> Option<&mut AnimCondition> {
    transition_of(a, t)?.conditions.get_mut(i)
}
fn state_of(a: &mut EditorApp, i: usize) -> Option<&mut AnimState> {
    a.graphs.animation_editor.ctl.as_mut()?.states.get_mut(i)
}
fn child_of(a: &mut EditorApp, s: usize, i: usize) -> Option<&mut BlendChild> {
    state_of(a, s)?.tree.children.get_mut(i)
}

/// A float lens through an optional target (scratch when it is gone).
macro_rules! lens_f {
    ($get:expr) => {
        move |a: &mut EditorApp| -> &mut f32 {
            if $get(a).is_some() { $get(a).expect("target") } else { &mut a.graphs.animation_editor.scratch_f }
        }
    };
}

fn param_names(a: &EditorApp, floats_only: bool) -> Vec<String> {
    a.graphs
        .animation_editor
        .ctl
        .as_ref()
        .map(|c| c.params.iter().filter(|p| !floats_only || p.ty == 0).map(|p| p.name.clone()).collect())
        .unwrap_or_default()
}

pub fn open_clip_in_editor(app: &mut EditorApp, path: &str) {
    <EditorApp as AnimationEditorExt>::open_clip_in_editor(app, path);
}
pub fn open_controller_in_editor(app: &mut EditorApp, path: &str) {
    <EditorApp as AnimationEditorExt>::open_controller_in_editor(app, path);
}
pub fn animation_automation(app: &mut EditorApp, c: &str) -> bool {
    <EditorApp as AnimationEditorExt>::animation_automation(app, c)
}
pub fn stop_animation_preview(app: &mut EditorApp) {
    <EditorApp as AnimationEditorExt>::stop_animation_preview(app);
}
pub fn animation_preview_playing(app: &EditorApp) -> bool {
    <EditorApp as AnimationEditorExt>::animation_preview_playing(app)
}
pub fn update_animation_preview(app: &mut EditorApp) {
    <EditorApp as AnimationEditorExt>::update_animation_preview(app);
}
pub fn draw_animation_window(app: &mut EditorApp) {
    <EditorApp as AnimationEditorExt>::draw_animation_window(app);
}
pub fn draw_animator_window(app: &mut EditorApp) {
    <EditorApp as AnimationEditorExt>::draw_animator_window(app);
}

impl AnimationEditorExt for EditorApp {
    fn open_clip_in_editor(&mut self, path: &str) {
        let Some(guid) = self.db().find_by_path(path).map(|r| r.guid.to_string()) else { return };
        self.stop_animation_preview();
        let clip = zengine_anim::load_clip(&mut self.db(), &guid).map(|c| (*c).clone());
        let a = &mut self.graphs.animation_editor;
        a.clip_ref = guid;
        if clip.is_some() {
            a.clip = clip;
            a.cached_clip = None;
        }
        a.sel_binding = -1;
        a.sel_key = -1;
        a.time = 0.0;
        a.scroll = -0.1;
        self.show.animation = true;
        self.focus_window("Animation");
    }

    fn open_controller_in_editor(&mut self, path: &str) {
        let Some(guid) = self.db().find_by_path(path).map(|r| r.guid.to_string()) else { return };
        let ctl = zengine_anim::load_controller(&mut self.db(), &guid).map(|c| (*c).clone());
        let a = &mut self.graphs.animation_editor;
        a.ctl_ref = guid;
        if ctl.is_some() {
            a.ctl = ctl;
        }
        a.sel_state = -1;
        a.sel_transition = -1;
        a.link_from = -2;
        self.show.animator = true;
        self.focus_window("Animator");
    }

    /// Automation commands of the animation windows (see the module docs).
    fn animation_automation(&mut self, c: &str) -> bool {
        let arg = |p: &str| c.strip_prefix(p).map(str::to_string);
        if let Some(p) = arg("open-clip:") {
            self.open_clip_in_editor(&p);
            return true;
        }
        if let Some(p) = arg("open-controller:") {
            self.open_controller_in_editor(&p);
            return true;
        }
        match c {
            "anim-preview" => {
                let a = &mut self.graphs.animation_editor;
                a.preview = true;
                a.need_pose = true;
                a.applied_time = -1.0;
                self.show.animation = true;
                return true;
            }
            "anim-record" => {
                self.graphs.animation_editor.record = true;
                return true;
            }
            "anim-play" => {
                self.graphs.animation_editor.playing = true;
                return true;
            }
            "anim-curves" => {
                self.graphs.animation_editor.curves.toggle();
                return true;
            }
            "create-terrain" => {
                let go = self.create_object("Terrain", None);
                let mut scene = self.scene_mut();
                scene.transform_mut(go).local_position = Vec3::new(-50.0, 0.0, -50.0);
                if let Some(cid) = scene.add_component(go, "Terrain")
                    && let Some(tr) = scene.get_as_mut::<Terrain>(cid)
                {
                    tr.ensure_data();
                    let n = tr.resolution.max(2) as usize;
                    for j in 0..n {
                        for i in 0..n {
                            let (x, z) = (i as f32 / (n - 1) as f32, j as f32 / (n - 1) as f32);
                            let h = 0.5 + 0.25 * (x * 9.0).sin() * (z * 7.0).cos() + 0.15 * (x * 23.0 + z * 11.0).sin();
                            if let Some(d) = tr.data.get_mut(j * n + i) {
                                *d = ((h * 0.4).clamp(0.0, 1.0) * 65535.0) as u16;
                            }
                        }
                    }
                    tr.mesh_dirty = true;
                    tr.revision += 1;
                }
                return true;
            }
            "create-particles" => {
                let go = self.create_object("Particle System", None);
                let mut scene = self.scene_mut();
                if let Some(cid) = scene.add_component(go, "ParticleSystem")
                    && let Some(ps) = scene.get_as_mut::<ParticleSystem>(cid)
                {
                    ps.blend = 1;
                    ps.start_color = zengine_math::Color::rgba(1.0, 0.6, 0.2, 1.0);
                    ps.end_color = zengine_math::Color::rgba(1.0, 0.1, 0.0, 0.0);
                    ps.rate = 120.0;
                    ps.size_min = 0.15;
                    ps.size_max = 0.35;
                    ps.gravity = 0.2;
                }
                let mut t = scene.transform_mut(go);
                t.local_position = Vec3::new(0.0, 0.5, 0.0);
                t.local_rotation = Quat::euler(Vec3::new(-90.0, 0.0, 0.0));
                return true;
            }
            "sync-solution" => {
                // Writes the .sln/.slnx/.csproj without launching an IDE.
                let managed = self.exe_dir.join("managed");
                let (f, _) = zengine_script::solution::write_script_solution(&self.project_root, &managed);
                log_info!("solution: {} {} {}", f.sln.display(), f.slnx.display(), f.csproj.display());
                let fmt = zengine_editor_core::panels::script_ide::SolutionFormat::Auto;
                let s = zengine_editor_core::panels::script_ide::resolve_solution(&self.project_root, &managed, fmt);
                log_info!("solution opened by default: {}", s.display());
                return true;
            }
            _ => {}
        }
        if let Some(t) = arg("anim-time:") {
            self.graphs.animation_editor.time = t.trim().parse().unwrap_or(0.0);
            self.graphs.animation_editor.need_pose = true;
            return true;
        }
        if let Some(k) = arg("ui-create:") {
            self.create_ui_element(&k);
            return true;
        }
        if let Some(p) = arg("window:") {
            let s = &mut self.show;
            let flag: Option<&mut bool> = match p.as_str() {
                "Profiler" => Some(&mut s.profiler),
                "Animation" => Some(&mut s.animation),
                "Animator" => Some(&mut s.animator),
                "Settings" | "Project Settings" => Some(&mut s.settings),
                "Lighting" => Some(&mut s.lighting),
                "Preferences" => Some(&mut s.prefs),
                "Build Profiles" | "Build Settings" => Some(&mut s.build),
                "Shortcuts" => Some(&mut s.shortcuts),
                "Physics Debugger" => Some(&mut s.physics_debugger),
                "Frame Debugger" => Some(&mut s.frame_debugger),
                "Memory Profiler" => Some(&mut s.memory_profiler),
                "Systems" => Some(&mut s.entity_systems),
                "Version Control" => Some(&mut s.vcs),
                "Package Manager" => Some(&mut s.packages),
                "Navigation" => Some(&mut s.navigation),
                "Timeline" => Some(&mut s.timeline),
                "Tile Palette" => Some(&mut s.tile_palette),
                "Test Runner" => Some(&mut s.test_runner),
                "References" => Some(&mut s.references),
                "Export Package" => Some(&mut s.export_package),
                "Import Package" => Some(&mut s.import_package),
                "Background Tasks" => Some(&mut s.tasks),
                "UI Builder" => Some(&mut s.ui_builder),
                "Console" => Some(&mut s.console),
                "Game" => Some(&mut s.game),
                "Scene" => Some(&mut s.scene),
                _ => None,
            };
            if let Some(f) = flag {
                *f = true;
            }
            self.focus_window(&p);
            return true;
        }
        if let Some(p) = arg("multi:") {
            // "A,B,C": the first becomes the primary selection.
            let mut first = true;
            for name in p.split(',') {
                let go = self.scene().find_by_name(name);
                if let Some(go) = go {
                    if first {
                        self.select(go);
                    } else {
                        self.toggle_select(go);
                    }
                    first = false;
                }
            }
            return true;
        }
        if let Some(p) = arg("prefab-create:") {
            let go = self.scene().find_by_name(&p);
            if let Some(go) = go {
                let e = self.engine.clone();
                let mut db = e.db().borrow_mut();
                let mut scene = e.scene().borrow_mut();
                zengine_assets::prefab::create_asset(&mut db, &mut scene, go, "Assets", false);
            }
            return true;
        }
        if let Some(p) = arg("prefab-instantiate:") {
            self.instantiate_prefab_asset(&p, None);
            return true;
        }
        if let Some(p) = arg("focus:") {
            self.focus_window(&p);
            return true;
        }
        if let Some(p) = arg("set-pos:") {
            // "Name:x,y,z" - simulates a gizmo / inspector edit.
            let (name, v) = p.split_once(':').unwrap_or((&p, ""));
            let go = self.scene().find_by_name(name);
            if let Some(go) = go {
                let mut f = [0.0f32; 3];
                for (i, x) in v.split(',').take(3).enumerate() {
                    match x.trim().parse() {
                        Ok(x) => f[i] = x,
                        Err(_) => break,
                    }
                }
                self.scene_mut().transform_mut(go).local_position = Vec3::new(f[0], f[1], f[2]);
            }
            return true;
        }
        if let Some(p) = arg("anim-select:") {
            let (b, k) = p.split_once(':').map_or((p.as_str(), None), |(b, k)| (b, Some(k)));
            self.graphs.animation_editor.sel_binding = b.trim().parse().unwrap_or(-1);
            self.graphs.animation_editor.sel_key = k.and_then(|k| k.trim().parse().ok()).unwrap_or(-1);
            return true;
        }
        false
    }

    // ------------------------------------------------------------------ preview / recording

    /// Restores the scene posed by a preview (before saving, playing, opening scenes).
    fn stop_animation_preview(&mut self) {
        let originals = std::mem::take(&mut self.graphs.animation_editor.originals);
        {
            let mut scene = self.scene_mut();
            for (id, snap) in &originals {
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
        let a = &mut self.graphs.animation_editor;
        a.baseline.clear();
        a.baseline_valid = false;
        a.preview = false;
        a.record = false;
        a.playing = false;
        a.applied_time = -1.0;
    }

    fn animation_preview_playing(&self) -> bool {
        self.graphs.animation_editor.preview && self.graphs.animation_editor.playing
    }

    /// Edit mode: the previewed clip poses the scene (and plays while previewing); recording turns changes into keys.
    fn update_animation_preview(&mut self) {
        if !self.graphs.animation_editor.preview {
            return;
        }
        let root = self.graphs.animation_editor.root_id;
        if self.engine.state() != PlayState::Edit
            || !self.scene().is_alive(root)
            || self.graphs.animation_editor.clip.is_none()
        {
            self.stop_animation_preview();
            return;
        }
        let dt = self.delta_time;
        let e = self.engine.clone();
        let a = &mut self.graphs.animation_editor;
        let clip = a.clip.as_mut().expect("clip");
        if a.playing && !a.record {
            a.time += dt;
            let len = clip.length.max(0.01);
            if clip.looping {
                a.time %= len;
            } else if a.time >= len {
                a.time = len;
                a.playing = false;
            }
        }
        // Fast path when paused and not recording: no scene borrow, no clip clone, no resampling.
        if !a.record && !a.need_pose && a.time == a.applied_time {
            return;
        }
        let mut scene = e.scene().borrow_mut();
        let objects = if a.record { subtree(&scene, root) } else { Vec::new() };

        // 1. Recording: anything changed since the last pose becomes a key at the time that was posed.
        let mut changed_clip = false;
        if a.record && a.baseline_valid {
            let t = a.applied_time.max(0.0);
            for &go in &objects {
                for p in collect_animatable(&scene, go) {
                    let Some(&base) = a.baseline.get(&key_for(go, &p.component, &p.property)) else { continue };
                    if (base - p.value).abs() < 1e-4 {
                        continue;
                    }
                    let Some(path) = animation_path_of(&scene, root, go) else { continue };
                    let b = clip.get_or_add(&path, &p.component, &p.property);
                    if b.curve.is_empty() && t > 1e-4 {
                        b.curve.set_key(0.0, base, KeyMode::Smooth, 1e-4);
                    }
                    b.curve.set_key(t, p.value, KeyMode::Smooth, 1e-4);
                    changed_clip = true;
                }
            }
            if changed_clip {
                clip.recalculate_length();
                a.clip_dirty = true;
                a.cached_clip = None;
            }
        }

        // 2. Pose (only when the clip, time, or explicit pose flag changed; reuses cached `Arc<AnimationClip>`).
        if a.need_pose || changed_clip || a.time != a.applied_time {
            let paths = clip
                .bindings
                .iter()
                .map(|b| b.path.as_str())
                .chain(clip.object_bindings.iter().map(|b| b.path.as_str()));
            for path in paths {
                let Some(go) = resolve_animation_path(&scene, root, path) else { continue };
                if a.originals.contains_key(&go) {
                    continue;
                }
                let Some(g) = scene.get(go) else { continue };
                let active = g.active_self();
                let comps = g.components().to_vec();
                let props = comps.into_iter().map(|c| (c, component_props(&scene, c))).collect();
                let t = scene.transform(go);
                let transform = (t.local_position, t.local_rotation, t.local_scale);
                a.originals.insert(go, Snapshot { active, props, transform });
            }
            if a.clip_dirty || changed_clip || a.cached_clip.is_none() {
                a.cached_clip = Some(Arc::new(clip.clone()));
            }
            let cached = a.cached_clip.as_ref().expect("cached clip");
            zengine_anim::sample(&mut scene, root, cached, a.time);
            a.applied_time = a.time;
            a.need_pose = false;
        }

        // 3. New baseline (what the scene looks like right now).
        if a.record {
            a.baseline.clear();
            for &go in &objects {
                for p in collect_animatable(&scene, go) {
                    a.baseline.insert(key_for(go, &p.component, &p.property), p.value);
                }
            }
            a.baseline_valid = true;
        } else {
            a.baseline_valid = false;
        }
    }

    // ------------------------------------------------------------------ Animation window

    fn draw_animation_window(&mut self) {
        self.dock_window(
            "Animation",
            Vec2::new(900.0, 320.0),
            |a| &mut a.show.animation,
            |app| app.draw_animation_content(),
        );
    }

    fn draw_animation_content(&mut self) {
        // Pick the animation root from the selection: nearest object with an Animator, else the selection.
        if let Some(sel) = self.selected_object()
            && self.graphs.animation_editor.root_id != sel
        {
            let new_root = {
                let scene = self.scene();
                let cur = self.graphs.animation_editor.root_id;
                let under = scene.is_alive(cur) && (sel == cur || scene.is_descendant_of(sel, cur));
                if under {
                    None
                } else {
                    let mut t = Some(sel);
                    let mut found = None;
                    while let Some(g) = t {
                        if scene.find_component::<Animator>(g).is_some() {
                            found = Some(g);
                            break;
                        }
                        t = scene.transform(g).parent();
                    }
                    Some(found.unwrap_or(sel))
                }
            };
            if let Some(r) = new_root
                && r != self.graphs.animation_editor.root_id
            {
                self.stop_animation_preview();
                self.graphs.animation_editor.root_id = r;
            }
        }
        let root = self.graphs.animation_editor.root_id;
        let has_root = self.scene().is_alive(root);

        // If the root's Animator references a clip and none is loaded, show it.
        if self.graphs.animation_editor.clip.is_none() && has_root {
            let an = self.scene().get_component::<Animator>(root).map(|a| (a.clip.clone(), a.controller.clone()));
            if let Some((mut r, ctl)) = an {
                if r.is_empty()
                    && !ctl.is_empty()
                    && let Some(c) = zengine_anim::load_controller(&mut self.db(), &ctl)
                    && let Some(s) = c.states.first()
                {
                    r = s.clip.clone();
                }
                if !r.is_empty() {
                    let clip = zengine_anim::load_clip(&mut self.db(), &r).map(|c| (*c).clone());
                    self.graphs.animation_editor.clip_ref = r;
                    if clip.is_some() {
                        self.graphs.animation_editor.clip = clip;
                        self.graphs.animation_editor.cached_clip = None;
                    }
                }
            }
        }

        // ---- header (a toolkit strip; events and keys are edited in the left column)
        self.toolkit_window("Animation Toolbar", |f, a| a.build_animation_toolbar_ui(f), None, 30.0, 0.0);
        if self.graphs.animation_editor.clip.is_none() || !has_root {
            return;
        }

        // ---- Space plays / pauses the preview (turning the preview on first), like the Play button. The window's
        // buttons and toggles take no keyboard focus, so Space never re-clicks the last one clicked.
        for (slot, n) in ["Animation Toolbar", "Animation Properties"].into_iter().enumerate() {
            let info = self.toolkit_host(n).map(|h| (h.panel().structure_version(), h.root()));
            if let Some((sv, root_el)) = info
                && self.graphs.animation_editor.focusable_ver[slot] != sv
            {
                self.graphs.animation_editor.focusable_ver[slot] = sv;
                let mut stack = vec![root_el];
                while let Some(e) = stack.pop() {
                    if e.is::<zengine_ui::uitk::Button>() || e.is::<zengine_ui::uitk::Toggle>() {
                        e.set_focusable(false);
                    }
                    stack.extend(e.children());
                }
            }
        }
        let key = zengine_editor_core::dock::key_of("Animation");
        let window_active = gui::is_window_focused()
            || gui::is_window_hovered()
            || zengine_editor_core::dock::with_dock(|d| {
                d.focused_key() == key || d.hovered_key().is_some_and(|k| k == key)
            });
        if window_active && self.editing() && !gui::want_text_input() && gui::is_key_pressed(gui::Key::Space, false) {
            let s = &mut self.graphs.animation_editor;
            if !s.record {
                if !s.preview {
                    s.preview = true;
                    s.need_pose = true;
                    s.applied_time = -1.0;
                }
                s.playing.toggle();
            }
        }

        // ---- add property
        if std::mem::take(&mut self.graphs.animation_editor.add_property) {
            menu::open_popup("##addprop");
        }
        if menu::begin_popup("##addprop") {
            self.animation_add_property_menu(root);
            menu::end_popup();
        }

        // ---- body: property list + dope sheet
        let list_w = 270.0;
        let at = gui::cursor_screen_pos();
        let h = gui::content_region_avail().y;
        self.toolkit_window("Animation Properties", |f, a| a.build_animation_properties_ui(f), None, h, list_w);
        gui::set_cursor_screen_pos(Vec2::new(at.x + list_w + 6.0, at.y));
        let mut sheet = std::mem::take(&mut self.graphs.animation_editor.sheet);
        sheet.draw("##timeline", Vec2::default(), |dl| self.draw_dope_sheet(dl));
        self.graphs.animation_editor.sheet = sheet;

        // Persist edits when no drag is in progress.
        let a = &mut self.graphs.animation_editor;
        if a.clip_dirty && a.drag == Drag::None && !gui::is_mouse_down(0) {
            let clip = a.clip.as_mut().expect("clip");
            clip.recalculate_length();
            let (r, c) = (a.clip_ref.clone(), clip.clone());
            a.clip_dirty = false;
            a.cached_clip = None;
            zengine_anim::save_clip(&mut self.db(), &r, &c);
        }
    }

    /// The Add Property menu (menu code): the animatable properties of the selected object under the root.
    fn animation_add_property_menu(&mut self, root: ObjectId) {
        let (target, path, props) = {
            let e = self.engine.clone();
            let scene = e.scene().borrow();
            let mut target = self.selected_object().unwrap_or(root);
            if target != root && !scene.is_descendant_of(target, root) {
                target = root;
            }
            let path = animation_path_of(&scene, root, target).unwrap_or_default();
            let props = collect_animatable(&scene, target);
            (target, path, props)
        };
        let name = self.scene().get(target).map(|g| g.name.clone()).unwrap_or_default();
        menu::caption(&name);
        let mut last_comp = String::new();
        for p in props {
            let a = &mut self.graphs.animation_editor;
            let Some(clip) = a.clip.as_mut() else { return };
            if clip.find(&path, &p.component, &p.property).is_some() {
                continue;
            }
            if p.component != last_comp {
                if !last_comp.is_empty() {
                    menu::separator();
                }
                menu::caption(&p.component);
                last_comp = p.component.clone();
            }
            if menu::menu_item(&p.property, None, false, true) {
                let b = clip.get_or_add(&path, &p.component, &p.property);
                if a.time > 1e-4 {
                    b.curve.set_key(0.0, p.value, KeyMode::Smooth, 1e-4);
                }
                b.curve.set_key(a.time, p.value, KeyMode::Smooth, 1e-4);
                clip.recalculate_length();
                a.clip_dirty = true;
                a.sel_binding = clip.bindings.len() as i32 - 1;
                a.sel_key = -1;
            }
        }
    }

    /// The dope sheet / curve canvas.
    fn draw_dope_sheet(&mut self, dl: &mut Canvas) {
        let editing = self.engine.state() == PlayState::Edit;
        let a = &mut self.graphs.animation_editor;
        let Some(clip) = a.clip.as_mut() else { return };
        let (p0, p1) = (dl.origin(), dl.max());
        let ruler_h = 22.0;
        let (hovered, mouse) = (dl.hovered, dl.mouse);

        // Value range for the curve view.
        let (mut vmin, mut vmax) = (0.0f32, 1.0f32);
        if a.curves
            && let Some(b) = clip.bindings.get(a.sel_binding.max(0) as usize).filter(|_| a.sel_binding >= 0)
            && let Some(k0) = b.curve.keys.first()
        {
            vmin = k0.value;
            vmax = k0.value;
            for k in &b.curve.keys {
                vmin = vmin.min(k.value);
                vmax = vmax.max(k.value);
            }
            let span = (vmax - vmin).max(0.5);
            vmin -= span * 0.25;
            vmax += span * 0.25;
        }
        let (curve_top, curve_bottom) = (p0.y + ruler_h + 8.0, p1.y - 8.0);

        // Zoom / pan.
        if hovered && dl.wheel != 0.0 {
            if dl.ctrl {
                let t_under = (mouse.x - p0.x) / a.zoom + a.scroll;
                a.zoom = (a.zoom * if dl.wheel > 0.0 { 1.15 } else { 1.0 / 1.15 }).clamp(20.0, 2000.0);
                a.scroll = t_under - (mouse.x - p0.x) / a.zoom;
            } else {
                a.scroll -= dl.wheel * 40.0 / a.zoom;
            }
        }
        let (zoom, scroll) = (a.zoom, a.scroll);
        let t_to_x = |t: f32| p0.x + (t - scroll) * zoom;
        let x_to_t = |x: f32| (x - p0.x) / zoom + scroll;
        let v_to_y = |v: f32| curve_bottom - (v - vmin) / (vmax - vmin) * (curve_bottom - curve_top);
        let y_to_v = |y: f32| vmin + (curve_bottom - y) / (curve_bottom - curve_top) * (vmax - vmin);

        dl.push_clip_rect(p0, p1);
        dl.add_rect_filled(p0, p1, theme::color("canvas"), 0.0);
        // Grid.
        let step = [0.01f32, 0.02, 0.05, 0.1, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0]
            .into_iter()
            .find(|s| s * zoom >= 50.0)
            .unwrap_or(1.0);
        let label_col = theme::color("canvas-text");
        let grid_col = theme::color("canvas-grid");
        let mut t = (scroll / step).floor() * step;
        while t_to_x(t) < p1.x {
            let x = t_to_x(t);
            dl.add_line(Vec2::new(x, p0.y + ruler_h), Vec2::new(x, p1.y), grid_col, 1.0);
            t += step;
        }
        dl.add_rect_filled(p0, Vec2::new(p1.x, p0.y + ruler_h), theme::color("canvas-ruler"), 0.0);
        let mut t = (scroll / step).floor() * step;
        while t_to_x(t) < p1.x {
            let x = t_to_x(t);
            dl.add_line(Vec2::new(x, p0.y + ruler_h - 8.0), Vec2::new(x, p0.y + ruler_h), label_col, 1.0);
            dl.add_text(Vec2::new(x + 3.0, p0.y + 5.0), label_col, &fmt_g(t as f64, 2));
            t += step;
        }
        // Clip end marker.
        let x = t_to_x(clip.length);
        dl.add_line(Vec2::new(x, p0.y + ruler_h), Vec2::new(x, p1.y), gui::rgba(220, 160, 60, 140), 1.5);
        // Animation event markers on the ruler.
        for (i, ev) in clip.events.iter().enumerate() {
            let x = t_to_x(ev.time);
            let col =
                if i as i32 == a.sel_event { gui::rgba(255, 220, 120, 255) } else { gui::rgba(235, 235, 240, 220) };
            dl.add_triangle_filled(
                Vec2::new(x - 5.0, p0.y + ruler_h - 10.0),
                Vec2::new(x + 5.0, p0.y + ruler_h - 10.0),
                Vec2::new(x, p0.y + ruler_h),
                col,
            );
            dl.add_line(Vec2::new(x, p0.y + ruler_h), Vec2::new(x, p1.y), (col & 0x00FF_FFFF) | (60u32 << 24), 1.0);
        }

        // Hit testing of keys.
        let curves = a.curves;
        let key_pos = |clip: &AnimationClip, bi: usize, ki: usize| {
            let k = clip.bindings[bi].curve.keys[ki];
            let y = if curves { v_to_y(k.value) } else { p0.y + ruler_h + ROW_H * bi as f32 + ROW_H * 0.5 };
            Vec2::new(t_to_x(k.time), y)
        };
        let (mut hit_binding, mut hit_key) = (-1i32, -1i32);
        if hovered && a.drag == Drag::None {
            let mut best = 64.0f32;
            for bi in 0..clip.bindings.len() {
                if curves && bi as i32 != a.sel_binding {
                    continue;
                }
                for ki in 0..clip.bindings[bi].curve.keys.len() {
                    let kp = key_pos(clip, bi, ki);
                    let d = (kp.x - mouse.x).powi(2) + (kp.y - mouse.y).powi(2);
                    if d < best {
                        best = d;
                        hit_binding = bi as i32;
                        hit_key = ki as i32;
                    }
                }
            }
        }

        // Rows / curves.
        if !curves {
            for bi in 0..clip.bindings.len() {
                let y = p0.y + ruler_h + ROW_H * bi as f32;
                if y > p1.y {
                    break;
                }
                if bi as i32 == a.sel_binding {
                    dl.add_rect_filled(Vec2::new(p0.x, y), Vec2::new(p1.x, y + ROW_H), gui::rgba(60, 95, 150, 60), 0.0);
                } else if bi & 1 != 0 {
                    dl.add_rect_filled(
                        Vec2::new(p0.x, y),
                        Vec2::new(p1.x, y + ROW_H),
                        gui::rgba(255, 255, 255, 6),
                        0.0,
                    );
                }
                for ki in 0..clip.bindings[bi].curve.keys.len() {
                    let c = key_pos(clip, bi, ki);
                    let sel = bi as i32 == a.sel_binding && ki as i32 == a.sel_key;
                    let hot = bi as i32 == hit_binding && ki as i32 == hit_key;
                    let col = if sel {
                        gui::rgba(255, 200, 70, 255)
                    } else if hot {
                        gui::rgba(255, 255, 255, 255)
                    } else {
                        gui::rgba(150, 200, 255, 255)
                    };
                    let r = 5.5;
                    let q = [
                        Vec2::new(c.x, c.y - r),
                        Vec2::new(c.x + r, c.y),
                        Vec2::new(c.x, c.y + r),
                        Vec2::new(c.x - r, c.y),
                    ];
                    dl.add_quad_filled(q[0], q[1], q[2], q[3], col);
                    dl.add_quad(q[0], q[1], q[2], q[3], gui::rgba(0, 0, 0, 160), 1.0);
                }
            }
        } else if a.sel_binding >= 0 && (a.sel_binding as usize) < clip.bindings.len() {
            // Value grid + curve.
            for i in 0..=4 {
                let v = vmin + (vmax - vmin) * i as f32 / 4.0;
                let y = v_to_y(v);
                dl.add_line(Vec2::new(p0.x, y), Vec2::new(p1.x, y), theme::color("canvas-grid"), 1.0);
                dl.add_text(Vec2::new(p0.x + 4.0, y - 14.0), theme::color("canvas-text"), &fmt_g(v as f64, 3));
            }
            let sb = a.sel_binding as usize;
            let curve = &clip.bindings[sb].curve;
            let samples = 2.max(((p1.x - p0.x) / 3.0) as i32);
            let pts: Vec<Vec2> = (0..samples)
                .map(|i| {
                    let t = x_to_t(p0.x + (p1.x - p0.x) * i as f32 / (samples - 1) as f32);
                    Vec2::new(t_to_x(t), v_to_y(curve.evaluate(t)))
                })
                .collect();
            for &[p0, p1] in pts.array_windows() {
                dl.add_line(p0, p1, gui::rgba(110, 220, 140, 255), 2.0);
            }
            for ki in 0..curve.keys.len() {
                let c = key_pos(clip, sb, ki);
                let sel = ki as i32 == a.sel_key;
                dl.add_circle_filled(
                    c,
                    5.0,
                    if sel { gui::rgba(255, 200, 70, 255) } else { gui::rgba(230, 235, 245, 255) },
                );
                dl.add_circle(c, 5.0, gui::rgba(0, 0, 0, 180), 1.0);
            }
        }

        // Time cursor.
        let x = t_to_x(a.time);
        let red = gui::rgba(235, 70, 60, 255);
        dl.add_line(Vec2::new(x, p0.y), Vec2::new(x, p1.y), red, 2.0);
        dl.add_triangle_filled(Vec2::new(x - 6.0, p0.y), Vec2::new(x + 6.0, p0.y), Vec2::new(x, p0.y + 10.0), red);
        dl.pop_clip_rect();

        // ---- interaction
        let mut commit_keys = false;
        if hovered && editing {
            if dl.clicked(0) {
                if mouse.y < p0.y + ruler_h {
                    a.drag = Drag::Scrub;
                } else if hit_binding >= 0 {
                    a.sel_binding = hit_binding;
                    a.sel_key = hit_key;
                    a.drag = Drag::Key;
                } else {
                    if !curves {
                        let row = ((mouse.y - p0.y - ruler_h) / ROW_H) as i32;
                        if row >= 0 && (row as usize) < clip.bindings.len() {
                            a.sel_binding = row;
                        }
                    }
                    a.sel_key = -1;
                    if dl.double_clicked(0) && a.sel_binding >= 0 && (a.sel_binding as usize) < clip.bindings.len() {
                        let curve = &mut clip.bindings[a.sel_binding as usize].curve;
                        let t = x_to_t(mouse.x).max(0.0);
                        let v = curve.evaluate(t);
                        a.sel_key = curve.set_key(t, v, KeyMode::Smooth, 1e-4) as i32;
                        commit_keys = true;
                    }
                }
            }
            if dl.clicked(2) {
                a.drag = Drag::Pan;
            }
            if dl.clicked(1) && hit_binding >= 0 {
                a.sel_binding = hit_binding;
                a.sel_key = hit_key;
                menu::open_popup("##keyctx");
            }
        }
        if a.drag != Drag::None {
            let down = if a.drag == Drag::Pan { dl.down(2) } else { dl.down(0) };
            if !down {
                if a.drag == Drag::Key {
                    commit_keys = true;
                }
                a.drag = Drag::None;
            } else if a.drag == Drag::Scrub {
                a.time = x_to_t(mouse.x).max(0.0);
                if dl.ctrl {
                    a.time = (a.time * 60.0).round() / 60.0;
                }
                a.need_pose = true;
            } else if a.drag == Drag::Pan {
                a.scroll -= dl.mouse_delta.x / a.zoom;
            } else if a.drag == Drag::Key && a.sel_binding >= 0 && a.sel_key >= 0 {
                let curve = &mut clip.bindings[a.sel_binding as usize].curve;
                if (a.sel_key as usize) < curve.keys.len() {
                    let mut k = curve.keys[a.sel_key as usize];
                    k.time = x_to_t(mouse.x).max(0.0);
                    if dl.ctrl {
                        k.time = (k.time * 60.0).round() / 60.0;
                    }
                    if curves {
                        k.value = y_to_v(mouse.y);
                    }
                    curve.keys.remove(a.sel_key as usize);
                    a.sel_key = curve.set_key(k.time, k.value, key_mode(k.mode), 1e-6) as i32;
                    a.need_pose = true;
                    a.clip_dirty = true;
                }
            }
        }
        if menu::begin_popup("##keyctx") {
            let (sb, sk) = (a.sel_binding, a.sel_key);
            if sb >= 0
                && (sb as usize) < clip.bindings.len()
                && sk >= 0
                && (sk as usize) < clip.bindings[sb as usize].curve.keys.len()
            {
                let (sb, sk) = (sb as usize, sk as usize);
                let curve = &mut clip.bindings[sb].curve;
                for (m, name) in KEY_MODES.iter().enumerate() {
                    if menu::menu_item(name, None, curve.keys[sk].mode == m as i32, true) {
                        curve.keys[sk].mode = m as i32;
                        commit_keys = true;
                    }
                }
                menu::separator();
                if menu::menu_item("Delete Key", None, false, true) {
                    curve.remove_key(sk);
                    a.sel_key = -1;
                    commit_keys = true;
                }
            }
            menu::end_popup();
        }
        if dl.focused && editing && dl.key_pressed(Key::Delete) && a.sel_binding >= 0 && a.sel_key >= 0 {
            if let Some(b) = clip.bindings.get_mut(a.sel_binding as usize) {
                b.curve.remove_key(a.sel_key as usize);
            }
            a.sel_key = -1;
            commit_keys = true;
        }
        if commit_keys {
            clip.recalculate_length();
            a.clip_dirty = true;
            a.need_pose = true;
        }
    }

    // ------------------------------------------------------------------ Animator window

    fn draw_animator_window(&mut self) {
        self.dock_window(
            "Animator",
            Vec2::new(900.0, 320.0),
            |a| &mut a.show.animator,
            |app| app.draw_animator_content(),
        );
    }

    fn draw_animator_content(&mut self) {
        // Follow the selected object's controller when nothing is loaded.
        if self.graphs.animation_editor.ctl.is_none()
            && let Some(sel) = self.selected_object()
        {
            let r = self.scene().get_component::<Animator>(sel).map(|a| a.controller.clone()).unwrap_or_default();
            let c = if r.is_empty() { None } else { zengine_anim::load_controller(&mut self.db(), &r) };
            if let Some(c) = c {
                self.graphs.animation_editor.ctl_ref = r;
                self.graphs.animation_editor.ctl = Some((*c).clone());
            }
        }

        // ---- header (a toolkit strip)
        self.toolkit_window("Animator Toolbar", |f, a| a.build_animator_toolbar_ui(f), None, 24.0, 0.0);
        let Some(layer_count) = self.graphs.animation_editor.ctl.as_ref().map(|c| c.layer_count() as i32) else {
            return;
        };
        if self.graphs.animation_editor.layer >= layer_count {
            self.graphs.animation_editor.layer = 0;
        }

        // Live state of the selected animator while playing.
        let mut live: Option<(String, f32)> = None;
        if self.engine.state() != PlayState::Edit
            && let Some(sel) = self.selected_object()
        {
            let an = self.scene().find_component::<Animator>(sel);
            if let Some(an) = an {
                live = self.engine.animation().borrow().current_state(an, self.graphs.animation_editor.layer as usize);
            }
        }

        // ---- left: layers and parameters (drawn before the layer swap)
        let at = gui::cursor_screen_pos();
        let h = gui::content_region_avail().y;
        self.toolkit_window("Animator Parameters", |f, a| a.build_animator_params_ui(f), None, h, 210.0);
        gui::set_cursor_screen_pos(Vec2::new(at.x + 216.0, at.y));
        // Extra layers are edited through the base-layer fields: swap in now, swap back before saving.
        let swapped = self.graphs.animation_editor.layer.max(0) as usize;
        if let Some(c) = self.graphs.animation_editor.ctl.as_mut() {
            c.swap_with_base(swapped);
        }

        // ---- right: graph + details
        let graph_at = gui::cursor_screen_pos();
        let graph_w = (gui::content_region_avail().x - 310.0).max(50.0);
        let mut changed = false;
        let mut graph = std::mem::take(&mut self.graphs.animation_editor.graph);
        graph.draw("##graph", Vec2::new(graph_w, 0.0), |dl| changed = self.draw_animator_graph(dl, live.as_ref()));
        self.graphs.animation_editor.graph = graph;
        gui::set_cursor_screen_pos(Vec2::new(graph_at.x + graph_w + 6.0, graph_at.y));
        let avail = gui::content_region_avail();
        self.toolkit_window("Animator Details", |f, a| a.build_animator_details_ui(f), None, avail.y, avail.x);

        let a = &mut self.graphs.animation_editor;
        if let Some(c) = a.ctl.as_mut() {
            c.swap_with_base(swapped);
        }
        if changed {
            a.ctl_dirty = true;
        }
        if a.ctl_dirty && !gui::is_mouse_down(0) {
            a.ctl_dirty = false;
            let (r, c) = (a.ctl_ref.clone(), a.ctl.clone());
            if let Some(c) = c {
                zengine_anim::save_controller(&mut self.db(), &r, &c);
            }
        }
    }

    /// The state graph canvas: true when the controller changed.
    fn draw_animator_graph(&mut self, dl: &mut Canvas, live: Option<&(String, f32)>) -> bool {
        let editing = self.engine.state() == PlayState::Edit;
        let a = &mut self.graphs.animation_editor;
        let Some(ctl) = a.ctl.as_mut() else { return false };
        let mut changed = false;
        let (p0, avail) = (dl.origin(), dl.size());
        let p1 = dl.max();
        let (hovered, mouse) = (dl.hovered, dl.mouse);

        dl.push_clip_rect(p0, p1);
        dl.add_rect_filled(p0, p1, theme::color("canvas"), 0.0);
        let mut x = a.pan.x % 24.0;
        while x < avail.x {
            dl.add_line(Vec2::new(p0.x + x, p0.y), Vec2::new(p0.x + x, p1.y), theme::color("canvas-grid"), 1.0);
            x += 24.0;
        }
        let mut y = a.pan.y % 24.0;
        while y < avail.y {
            dl.add_line(Vec2::new(p0.x, p0.y + y), Vec2::new(p1.x, p0.y + y), theme::color("canvas-grid"), 1.0);
            y += 24.0;
        }

        let node_size = Vec2::new(140.0, 36.0);
        let pan = a.pan;
        let node_pos = |ctl: &AnimatorController, idx: i32| {
            if idx < 0 {
                // Any State.
                return Vec2::new(p0.x + pan.x, p0.y + pan.y + 220.0);
            }
            let s = &ctl.states[idx as usize];
            Vec2::new(p0.x + pan.x + s.position.x, p0.y + pan.y + s.position.y)
        };
        let node_center = |ctl: &AnimatorController, idx: i32| {
            let p = node_pos(ctl, idx);
            Vec2::new(p.x + node_size.x * 0.5, p.y + node_size.y * 0.5)
        };
        // Intersection of the ray center -> toward with the node rectangle.
        let edge_point = |c: Vec2, toward: Vec2| {
            let (dx, dy) = (toward.x - c.x, toward.y - c.y);
            let (hx, hy) = (node_size.x * 0.5, node_size.y * 0.5);
            let s = (if dx.abs() > 1e-4 { hx / dx.abs() } else { 1e9 }).min(if dy.abs() > 1e-4 {
                hy / dy.abs()
            } else {
                1e9
            });
            Vec2::new(c.x + dx * s, c.y + dy * s)
        };
        let dist_to_segment = |p: Vec2, a0: Vec2, b0: Vec2| {
            let (vx, vy) = (b0.x - a0.x, b0.y - a0.y);
            let (wx, wy) = (p.x - a0.x, p.y - a0.y);
            let l2 = vx * vx + vy * vy;
            let t = if l2 > 0.0 { ((wx * vx + wy * vy) / l2).clamp(0.0, 1.0) } else { 0.0 };
            let (dx, dy) = (a0.x + vx * t - p.x, a0.y + vy * t - p.y);
            (dx * dx + dy * dy).sqrt()
        };

        // Transitions (O(1) state-name lookup instead of O(T * S)).
        let state_idx: HashMap<&str, i32> =
            ctl.states.iter().enumerate().map(|(i, s)| (s.name.as_str(), i as i32)).collect();
        let mut hit_transition = -1i32;
        for (i, t) in ctl.transitions.iter().enumerate() {
            let from = if t.from.is_empty() { Some(-1) } else { state_idx.get(t.from.as_str()).copied() };
            let (Some(from), Some(to)) = (from, state_idx.get(t.to.as_str()).copied()) else { continue };
            let (c0, c1) = (node_center(ctl, from), node_center(ctl, to));
            let d = Vec2::new(c1.x - c0.x, c1.y - c0.y);
            let len = (d.x * d.x + d.y * d.y).sqrt().max(1.0);
            // Separate opposite arrows.
            let off = Vec2::new(-d.y / len * 7.0, d.x / len * 7.0);
            let s0 = edge_point(Vec2::new(c0.x + off.x, c0.y + off.y), Vec2::new(c1.x + off.x, c1.y + off.y));
            let s1 = edge_point(Vec2::new(c1.x + off.x, c1.y + off.y), Vec2::new(c0.x + off.x, c0.y + off.y));
            if hovered && dist_to_segment(mouse, s0, s1) < 6.0 {
                hit_transition = i as i32;
            }
            let col = if i as i32 == a.sel_transition {
                gui::rgba(255, 200, 70, 255)
            } else if i as i32 == hit_transition {
                gui::rgba(255, 255, 255, 255)
            } else {
                gui::rgba(170, 175, 190, 255)
            };
            dl.add_line(s0, s1, col, 2.0);
            let dd = Vec2::new(s1.x - s0.x, s1.y - s0.y);
            let l = (dd.x * dd.x + dd.y * dd.y).sqrt().max(1.0);
            let (u, n) = (Vec2::new(dd.x / l, dd.y / l), Vec2::new(-dd.y / l, dd.x / l));
            dl.add_triangle_filled(
                s1,
                Vec2::new(s1.x - u.x * 10.0 + n.x * 5.0, s1.y - u.y * 10.0 + n.y * 5.0),
                Vec2::new(s1.x - u.x * 10.0 - n.x * 5.0, s1.y - u.y * 10.0 - n.y * 5.0),
                col,
            );
        }

        // Link being created.
        if a.link_from != -2 && (a.link_from < 0 || (a.link_from as usize) < ctl.states.len()) {
            let c0 = node_center(ctl, a.link_from);
            dl.add_line(edge_point(c0, mouse), mouse, gui::rgba(120, 200, 255, 255), 2.0);
        }

        // Nodes (index -1 is the Any State node).
        let mut hit_node = -2i32;
        for idx in (-1..ctl.states.len() as i32).rev() {
            let np = node_pos(ctl, idx);
            if hovered
                && mouse.x >= np.x
                && mouse.x <= np.x + node_size.x
                && mouse.y >= np.y
                && mouse.y <= np.y + node_size.y
            {
                hit_node = idx;
                break;
            }
        }
        for idx in -1..ctl.states.len() as i32 {
            let np = node_pos(ctl, idx);
            let np1 = Vec2::new(np.x + node_size.x, np.y + node_size.y);
            let is_any = idx < 0;
            let name = if is_any { "Any State".to_string() } else { ctl.states[idx as usize].name.clone() };
            let is_default = !is_any && name == ctl.default_state;
            let fill = if is_any {
                gui::rgba(60, 150, 160, 255)
            } else if is_default {
                gui::rgba(205, 120, 40, 255)
            } else {
                gui::rgba(70, 74, 84, 255)
            };
            dl.add_rect_filled(np, np1, fill, 6.0);
            if let Some((ls, ln)) = live
                && !is_any
                && !ls.is_empty()
                && *ls == name
            {
                let w = node_size.x * (ln - ln.floor()).clamp(0.0, 1.0);
                dl.add_rect_filled(
                    Vec2::new(np.x, np1.y - 5.0),
                    Vec2::new(np.x + w, np1.y),
                    gui::rgba(110, 220, 140, 255),
                    2.0,
                );
            }
            let sel = idx == a.sel_state && a.sel_transition < 0;
            let border = if sel { gui::rgba(255, 220, 90, 255) } else { gui::rgba(0, 0, 0, 200) };
            dl.add_rect(np, np1, border, 6.0, if sel { 3.0 } else { 1.5 });
            let ts = dl.calc_text_size(&name);
            dl.add_text(
                Vec2::new(np.x + (node_size.x - ts.x) * 0.5, np.y + (node_size.y - ts.y) * 0.5 - 2.0),
                gui::rgba(245, 245, 250, 255),
                &name,
            );
        }
        dl.pop_clip_rect();

        // Interaction.
        if hovered {
            if dl.clicked(0) {
                if a.link_from != -2 {
                    if hit_node >= 0 && hit_node != a.link_from {
                        let from = if a.link_from < 0 {
                            String::new()
                        } else {
                            ctl.states.get(a.link_from as usize).map(|s| s.name.clone()).unwrap_or_default()
                        };
                        let t = AnimTransition {
                            from,
                            to: ctl.states[hit_node as usize].name.clone(),
                            has_exit_time: a.link_from >= 0,
                            ..Default::default()
                        };
                        ctl.transitions.push(t);
                        a.sel_transition = ctl.transitions.len() as i32 - 1;
                        changed = true;
                    }
                    a.link_from = -2;
                } else if hit_node >= 0 {
                    a.sel_state = hit_node;
                    a.sel_transition = -1;
                    a.drag_state = hit_node;
                } else if hit_node == -1 {
                    a.sel_state = -1;
                    a.sel_transition = -1;
                } else if hit_transition >= 0 {
                    a.sel_transition = hit_transition;
                    a.sel_state = -1;
                } else {
                    a.sel_state = -1;
                    a.sel_transition = -1;
                }
            }
            if dl.clicked(1) {
                if hit_node >= 0 {
                    a.sel_state = hit_node;
                }
                a.ctx_mouse = mouse;
                menu::open_popup(match hit_node {
                    n if n >= 0 => "##statectx",
                    -1 => "##anyctx",
                    _ => "##canvasctx",
                });
            }
        }
        if a.drag_state >= 0 {
            if dl.down(0) && editing && (a.drag_state as usize) < ctl.states.len() {
                let s = &mut ctl.states[a.drag_state as usize];
                s.position.x += dl.mouse_delta.x;
                s.position.y += dl.mouse_delta.y;
                if dl.mouse_delta.x != 0.0 || dl.mouse_delta.y != 0.0 {
                    changed = true;
                }
            } else {
                a.drag_state = -1;
            }
        }
        if dl.dragging(2, 6.0) && hovered {
            a.pan.x += dl.mouse_delta.x;
            a.pan.y += dl.mouse_delta.y;
        }
        if menu::begin_popup("##canvasctx") {
            if menu::menu_item("Create State", None, false, true) && editing {
                let mut s = AnimState { name: "New State".into(), ..Default::default() };
                let mut n = 1;
                while ctl.find_state(&s.name).is_some() {
                    s.name = format!("New State {n}");
                    n += 1;
                }
                s.position = Vec2::new(
                    a.ctx_mouse.x - p0.x - a.pan.x - node_size.x * 0.5,
                    a.ctx_mouse.y - p0.y - a.pan.y - node_size.y * 0.5,
                );
                if ctl.default_state.is_empty() {
                    ctl.default_state = s.name.clone();
                }
                ctl.states.push(s);
                a.sel_state = ctl.states.len() as i32 - 1;
                changed = true;
            }
            menu::end_popup();
        }
        if menu::begin_popup("##statectx") {
            if a.sel_state >= 0 && (a.sel_state as usize) < ctl.states.len() && editing {
                let si = a.sel_state as usize;
                if menu::menu_item("Set as Default State", None, false, true) {
                    ctl.default_state = ctl.states[si].name.clone();
                    changed = true;
                }
                if menu::menu_item("Make Transition", None, false, true) {
                    a.link_from = a.sel_state;
                }
                if menu::menu_item("Delete State", None, false, true) {
                    let n = ctl.states.remove(si).name;
                    ctl.transitions.retain(|t| t.from != n && t.to != n);
                    if ctl.default_state == n {
                        ctl.default_state = ctl.states.first().map(|s| s.name.clone()).unwrap_or_default();
                    }
                    a.sel_state = -1;
                    a.sel_transition = -1;
                    changed = true;
                }
            }
            menu::end_popup();
        }
        if menu::begin_popup("##anyctx") {
            if menu::menu_item("Make Transition", None, false, true) && editing {
                a.link_from = -1;
            }
            menu::end_popup();
        }
        if dl.focused
            && editing
            && dl.key_pressed(Key::Delete)
            && a.sel_transition >= 0
            && ctl.transitions.try_remove(a.sel_transition as usize).is_some()
        {
            a.sel_transition = -1;
            changed = true;
        }
        changed
    }

    fn build_animation_toolbar_ui(&mut self, f: &mut Form<EditorApp>) {
        use_anim_styles(f);
        f.begin_box("an");
        // ---- header
        f.begin_row("an-row");
        let clip = f.choice(
            "",
            |a| with_asset_list(a, AssetType::Animation, |l| l.iter().map(|c| c.0.clone()).collect()),
            |a| {
                let cur = a.graphs.animation_editor.clip_ref.as_str();
                with_asset_list(a, AssetType::Animation, |l| l.iter().position(|c| c.2 == cur).map_or(-1, |i| i as i32))
            },
            |a, i| {
                let p = with_asset_list(a, AssetType::Animation, |l| {
                    l.get(i.max(0) as usize).filter(|_| i >= 0).map(|c| c.1.clone())
                });
                if let Some(p) = p {
                    a.open_clip_in_editor(&p);
                }
            },
        );
        clip.set_style("width", "180px");
        f.on_sync(move |a| {
            if a.graphs.animation_editor.clip.is_none() {
                clip.text_element().set_text("(no clip)");
            }
        });
        f.btn(
            "New Clip",
            |a| {
                let p = a.new_animation_clip_asset("New Animation");
                a.open_clip_in_editor(&p);
                if let Some(sel) = a.selected_object() {
                    let has = a.scene().find_component::<Animator>(sel).is_some();
                    if !has {
                        let r = a.graphs.animation_editor.clip_ref.clone();
                        let mut scene = a.scene_mut();
                        if let Some(c) = scene.add_component(sel, "Animator")
                            && let Some(an) = scene.get_as_mut::<Animator>(c)
                        {
                            an.clip = r;
                        }
                        drop(scene);
                        a.mark_changed("Add Animator");
                    }
                    a.graphs.animation_editor.root_id = sel;
                }
            },
            "",
        );
        let preview = f.bool(
            "",
            |a| a.graphs.animation_editor.preview,
            |a, on| {
                if on {
                    let s = &mut a.graphs.animation_editor;
                    s.preview = true;
                    s.need_pose = true;
                    s.applied_time = -1.0;
                } else {
                    a.stop_animation_preview();
                }
            },
        );
        preview.set_text("Preview");
        f.enable_if(preview, |a| is_editing(a) && a.graphs.animation_editor.clip.is_some() && has_root(a));
        let record = f.btn(
            "Record",
            |a| {
                let s = &mut a.graphs.animation_editor;
                s.record.toggle();
                s.playing = false;
                s.baseline_valid = false;
            },
            "",
        );
        let play = f.btn(
            "Play",
            |a| {
                if !a.graphs.animation_editor.record {
                    a.graphs.animation_editor.playing.toggle();
                }
            },
            "",
        );
        let can_preview = |a: &mut EditorApp| {
            is_editing(a)
                && a.graphs.animation_editor.clip.is_some()
                && has_root(a)
                && a.graphs.animation_editor.preview
        };
        f.enable_if(record, can_preview);
        f.enable_if(play, can_preview);
        f.on_sync(move |a| {
            let s = &a.graphs.animation_editor;
            record.set_text(if s.record { "Recording" } else { "Record" });
            record.enable_class("an-record--on", s.record);
            play.set_text(if s.playing { "Pause" } else { "Play" });
        });
        let time = f.number(
            "",
            false,
            |a| a.graphs.animation_editor.time as f64,
            |a, v| {
                a.graphs.animation_editor.time = (v as f32).max(0.0);
                a.graphs.animation_editor.need_pose = true;
            },
        );
        *time.kind().format.borrow_mut() = "%.2fs".into();
        time.add_class("an-num");
        let clip_bits = f.begin_row("an-row");
        clip_bits.set_style("height", "auto");
        f.bool(
            "",
            |a| a.graphs.animation_editor.clip.as_ref().is_some_and(|c| c.looping),
            |a, on| {
                if let Some(c) = a.graphs.animation_editor.clip.as_mut() {
                    c.looping = on;
                    a.graphs.animation_editor.clip_dirty = true;
                }
            },
        )
        .set_text("Loop");
        f.dyn_text(
            |a| a.graphs.animation_editor.clip.as_ref().map(|c| format!("Length {:.2}s", c.length)).unwrap_or_default(),
            "an-dim",
        );
        f.bool_at("", |a| &mut a.graphs.animation_editor.curves).set_text("Curves");
        f.end();
        f.show_if(clip_bits, |a| a.graphs.animation_editor.clip.is_some());
        f.flex();
        let warn = f.text("Editing is disabled in Play Mode.", "an-warn");
        f.show_if(warn, |a| !is_editing(a) && a.graphs.animation_editor.clip.is_some() && has_root(a));
        let t =
            f.text("Select an object and press New Clip, or pick an Animation asset in the Project panel.", "an-dim");
        f.show_if(t, |a| a.graphs.animation_editor.clip.is_none());
        let t = f.text("Select the object that should be animated.", "an-dim");
        f.show_if(t, |a| a.graphs.animation_editor.clip.is_some() && !has_root(a));
        f.end();

        f.end();
    }

    /// Writes a new empty clip `<current folder>/<name>.anim` (unique name): its path (C++
    /// `AssetDatabase::CreateAnimationAsset`).
    fn new_animation_clip_asset(&mut self, name: &str) -> String {
        let folder = self.current_folder.clone();
        let mut db = self.db();
        let rel = db.unique_path(&folder, name, ".anim");
        let c = AnimationClip { name: name.to_string(), ..Default::default() };
        let _ =
            files::write_text_file(db.absolute_path(&rel), &(zengine_editor_core::json_dump(&c.to_json(), 2) + "\n"));
        db.refresh();
        rel
    }

    fn build_animation_properties_ui(&mut self, f: &mut Form<EditorApp>) {
        use_anim_styles(f);
        f.begin_box("an-props");
        // Aligns the rows with the timeline lanes (ruler plus the canvas padding).
        let spacer = f.space(24.0);
        spacer.set_style("height", "25px");
        let q = f.queue();
        let list = f.list(
            |a| a.graphs.animation_editor.clip.as_ref().map_or(0, |c| c.bindings.len() as i32),
            move || {
                let row = VisualElement::new();
                row.add_class("an-prop");
                row.add(Label::new("")).add_class("an-prop__name");
                row.add(Label::new("")).add_class("an-prop__value");
                let r = row.el();
                let q = q.clone();
                row.register_callback(EventType::PointerDown, move |e| {
                    if e.button != 1 {
                        return;
                    }
                    let i = row_index(r);
                    let Some(panel) = r.panel() else { return };
                    let q = q.clone();
                    let pos = e.position;
                    q.clone().push(move |a: &mut EditorApp| {
                        if a.engine.state() != PlayState::Edit {
                            return;
                        }
                        let q2 = q.clone();
                        let item = MenuItem::new("Remove Property", move || {
                            q2.push(move |a: &mut EditorApp| {
                                let s = &mut a.graphs.animation_editor;
                                let Some(c) = s.clip.as_mut() else { return };
                                if i < 0 || i as usize >= c.bindings.len() {
                                    return;
                                }
                                c.remove(i as usize);
                                c.recalculate_length();
                                s.clip_dirty = true;
                                s.sel_binding = -1;
                                s.sel_key = -1;
                            })
                        });
                        zengine_ui::uitk::show_menu(&panel, pos, vec![item], 0.0);
                    });
                });
                row.upcast()
            },
            |a, row, i| {
                let s = &a.graphs.animation_editor;
                let Some(b) = s.clip.as_ref().and_then(|c| c.bindings.get(i as usize)).cloned() else { return };
                let time = s.time;
                let root = s.root_id;
                let target = {
                    let scene = a.scene();
                    if scene.is_alive(root) { resolve_animation_path(&scene, root, &b.path) } else { None }
                };
                let name = row.child_at(0);
                let text = format!(
                    "{}{}.{}",
                    if b.path.is_empty() { String::new() } else { format!("{} : ", b.path) },
                    b.component,
                    b.property
                );
                if name.text() != text {
                    name.set_text(&text);
                }
                name.enable_class("an-prop__name--missing", target.is_none());
                let tip = if target.is_some() {
                    String::new()
                } else {
                    format!("Object '{}' was not found under the root", b.path)
                };
                if name.tooltip() != tip {
                    name.set_tooltip(&tip);
                }
                let v = format!("{:.2}", b.curve.evaluate(time));
                if row.child_at(1).text() != v {
                    row.child_at(1).set_text(&v);
                }
            },
            "",
        );
        list.set_fixed_item_height(ROW_H);
        f.on_sync(move |a| {
            let s = a.graphs.animation_editor.sel_binding;
            let cur = list.selected_indices();
            let want: Vec<i32> = if s >= 0 && s < list.item_count() { vec![s] } else { Vec::new() };
            if cur != want {
                list.set_selection(&want, false);
            }
        });
        let q = f.queue();
        list.set_on_selection_changed(move |sel| {
            if let Some(&i) = sel.first() {
                q.push(move |a: &mut EditorApp| {
                    a.graphs.animation_editor.sel_binding = i;
                    a.graphs.animation_editor.sel_key = -1;
                });
            }
        });
        let note = f.note("No properties. Use Add Property or enable Record.");
        f.show_if(note, |a| a.graphs.animation_editor.clip.as_ref().is_some_and(|c| c.bindings.is_empty()));
        let add_prop = f.btn("Add Property", |a| a.graphs.animation_editor.add_property = true, "an-wide");
        f.enable_if(add_prop, is_editing);

        // ---- details: events and the selected key, one field per line
        f.begin_scroll("an-details");
        f.begin_row("an-head");
        f.text("Events", "an-head__title");
        f.flex();
        let add_event = f.btn(
            "+ Event",
            |a| {
                let s = &mut a.graphs.animation_editor;
                let time = s.time;
                let Some(c) = s.clip.as_mut() else { return };
                let ev = AnimationEvent { time, function: "OnAnimationEvent".into(), ..Default::default() };
                c.events.push(ev.clone());
                c.events.sort_by(|x, y| x.time.total_cmp(&y.time));
                for (i, e) in c.events.iter().enumerate() {
                    if e.time == ev.time && e.function == ev.function {
                        s.sel_event = i as i32;
                    }
                }
                s.clip_dirty = true;
            },
            "",
        );
        add_event.set_tooltip("Add an event at the current time: the named method is called on the object's scripts");
        f.enable_if(add_event, is_editing);
        f.end();
        f.rebuilding(
            |a| {
                let s = &a.graphs.animation_editor;
                let mut k = format!("{}|", s.sel_event);
                if let Some(c) = &s.clip {
                    k.extend(c.events.iter().map(|e| format!("{:.3}{};", e.time, e.function)));
                }
                k
            },
            |b, app| {
                let s = &app.graphs.animation_editor;
                let Some(c) = &s.clip else { return };
                if c.events.is_empty() {
                    b.text("No events", "an-dim");
                }
                for (i, ev) in c.events.iter().enumerate() {
                    let chip = b.btn(
                        &format!("{:.2}s   {}", ev.time, ev.function),
                        move |a| {
                            let s = &mut a.graphs.animation_editor;
                            let Some(t) = s.clip.as_ref().and_then(|c| c.events.get(i)).map(|e| e.time) else { return };
                            s.sel_event = i as i32;
                            s.time = t;
                            s.need_pose = true;
                        },
                        "an-chip an-event",
                    );
                    chip.enable_class("an-chip--on", s.sel_event == i as i32);
                }
            },
            "",
        );
        let ev_fields = f.begin_box("an-fields");
        f.number(
            "Time",
            false,
            |a| *ev_time(a) as f64,
            |a, v| {
                if a.graphs.animation_editor.event_valid() {
                    *ev_time(a) = (v as f32).max(0.0);
                    clip_dirty(a);
                }
            },
        );
        f.text_at_with("Function", ev_function, false, clip_dirty);
        f.text_at_with("String", ev_string, false, clip_dirty);
        f.float_at_with("Float", ev_float, 0.0, 0.0, clip_dirty);
        f.int_at_with("Int", ev_int, i32::MIN, i32::MAX, clip_dirty);
        f.btn(
            "Delete Event",
            |a| {
                let s = &mut a.graphs.animation_editor;
                if !s.event_valid() {
                    return;
                }
                let i = s.sel_event as usize;
                if let Some(c) = s.clip.as_mut() {
                    c.events.remove(i);
                }
                s.sel_event = -1;
                s.clip_dirty = true;
            },
            "an-wide",
        );
        f.end();
        f.show_if(ev_fields, |a| a.graphs.animation_editor.event_valid());
        f.enable_if(ev_fields, is_editing);

        let key_fields = f.begin_box("an-fields");
        f.begin_row("an-head");
        f.text("Key", "an-head__title");
        f.end();
        f.number(
            "Time",
            false,
            |a| a.graphs.animation_editor.selected_key().map_or(0.0, |k| k.time as f64),
            |a, v| {
                if let Some(k) = a.graphs.animation_editor.selected_key() {
                    k.time = (v as f32).clamp(0.0, 600.0);
                    key_changed(a);
                }
            },
        );
        f.number(
            "Value",
            false,
            |a| a.graphs.animation_editor.selected_key().map_or(0.0, |k| k.value as f64),
            |a, v| {
                if let Some(k) = a.graphs.animation_editor.selected_key() {
                    k.value = v as f32;
                    key_changed(a);
                }
            },
        );
        f.choice_static(
            "Mode",
            KEY_MODES.map(String::from).to_vec(),
            |a| a.graphs.animation_editor.selected_key().map_or(0, |k| k.mode),
            |a, m| {
                if let Some(k) = a.graphs.animation_editor.selected_key() {
                    k.mode = m;
                    key_changed(a);
                }
            },
        );
        f.end();
        f.show_if(key_fields, |a| a.graphs.animation_editor.key_valid() && is_editing(a));
        f.end();
        f.end();
    }

    fn build_animator_toolbar_ui(&mut self, f: &mut Form<EditorApp>) {
        use_anim_styles(f);
        f.begin_box("an");
        f.begin_row("an-row");
        let pick = f.choice(
            "",
            |a| with_asset_list(a, AssetType::Controller, |l| l.iter().map(|c| c.0.clone()).collect()),
            |a| {
                let cur = a.graphs.animation_editor.ctl_ref.as_str();
                with_asset_list(a, AssetType::Controller, |l| {
                    l.iter().position(|c| c.2 == cur).map_or(-1, |i| i as i32)
                })
            },
            |a, i| {
                let p = with_asset_list(a, AssetType::Controller, |l| {
                    l.get(i.max(0) as usize).filter(|_| i >= 0).map(|c| c.1.clone())
                });
                if let Some(p) = p {
                    a.open_controller_in_editor(&p);
                }
            },
        );
        pick.set_style("width", "200px");
        f.on_sync(move |a| {
            if a.graphs.animation_editor.ctl.is_none() {
                pick.text_element().set_text("(no controller)");
            }
        });
        f.btn(
            "New Controller",
            |a| {
                let folder = a.current_folder.clone();
                let p = zengine_anim::create_controller_asset(&mut a.db(), &folder, "New Controller");
                a.open_controller_in_editor(&p);
                if let Some(sel) = a.selected_object() {
                    let r = a.graphs.animation_editor.ctl_ref.clone();
                    let mut scene = a.scene_mut();
                    let an = scene.find_component::<Animator>(sel).or_else(|| scene.add_component(sel, "Animator"));
                    if let Some(an) = an.and_then(|c| scene.get_as_mut::<Animator>(c)) {
                        an.controller = r;
                    }
                    drop(scene);
                    a.mark_changed("Assign Controller");
                }
            },
            "",
        );
        let t = f.text("Create or pick an Animator Controller asset.", "an-dim");
        f.show_if(t, |a| a.graphs.animation_editor.ctl.is_none());
        f.end();
        f.end();
    }

    fn build_animator_params_ui(&mut self, f: &mut Form<EditorApp>) {
        use_animator_styles(f);
        f.begin_scroll("am-panel");
        // Layers.
        f.begin_box("am-head");
        f.text("Layers", "am-head__title");
        f.btn(
            "+",
            |a| {
                let s = &mut a.graphs.animation_editor;
                let Some(c) = s.ctl.as_mut() else { return };
                c.layers.push(AnimLayer { name: format!("Layer {}", c.layer_count()), ..Default::default() });
                s.layer = c.layer_count() as i32 - 1;
                s.sel_state = -1;
                s.sel_transition = -1;
                s.ctl_dirty = true;
            },
            "ed-mini",
        );
        f.end();
        f.rebuilding(
            |a| {
                let s = &a.graphs.animation_editor;
                let Some(c) = &s.ctl else { return String::new() };
                let mut k = format!("{}|{}", s.layer, c.base_layer_name);
                k.extend(c.layers.iter().map(|l| format!("|{}#{}", l.name, l.mask.len())));
                k
            },
            |b, app| app.build_animator_layers_block(b),
            "",
        );

        // Parameters (shared by all layers).
        f.begin_box("am-head");
        f.text("Parameters", "am-head__title");
        let add = f.btn_plain("+", "ed-mini");
        let q = f.queue();
        add.set_clicked(move || {
            let Some(panel) = add.el().panel() else { return };
            let wb = add.el().world_bound();
            let items: Vec<MenuItem> = (0..4)
                .map(|t| {
                    let q = q.clone();
                    MenuItem::new(PARAM_TYPE_NAMES[t], move || {
                        q.push(move |a: &mut EditorApp| {
                            let Some(c) = a.graphs.animation_editor.ctl.as_mut() else { return };
                            let base = format!("New{}", PARAM_TYPE_NAMES[t]);
                            let mut name = base.clone();
                            let mut n = 1;
                            while c.find_param(&name).is_some() {
                                name = format!("{base}{n}");
                                n += 1;
                            }
                            c.params.push(AnimParam { name, ty: t as i32, ..Default::default() });
                            a.graphs.animation_editor.ctl_dirty = true;
                        })
                    })
                })
                .collect();
            zengine_ui::uitk::show_menu(&panel, Vec2::new(wb.x, wb.bottom()), items, 0.0);
        });
        f.end();
        f.rebuilding(
            |a| {
                let Some(c) = &a.graphs.animation_editor.ctl else { return String::new() };
                c.params.iter().map(|p| format!("{},", p.ty)).collect()
            },
            |b, app| app.build_animator_params_block(b),
            "",
        );
        f.end();
    }

    fn build_animator_layers_block(&mut self, b: &mut Form<EditorApp>) {
        let s = &self.graphs.animation_editor;
        let Some(c) = &s.ctl else { return };
        let layer = s.layer;
        for li in 0..c.layer_count() as i32 {
            let ln = if li == 0 { c.base_layer_name.clone() } else { c.layers[li as usize - 1].name.clone() };
            let row = b.btn(
                &ln,
                move |a| {
                    let s = &mut a.graphs.animation_editor;
                    s.layer = li;
                    s.sel_state = -1;
                    s.sel_transition = -1;
                },
                "am-layer",
            );
            row.enable_class("am-layer--on", layer == li);
        }
        if layer <= 0 || layer as usize > c.layers.len() {
            return;
        }
        let mask = c.layers[layer as usize - 1].mask.clone();
        b.text_at_with("Name", layer_name, false, ctl_dirty);
        let w = b.range_at("Weight", layer_weight, 0.0, 1.0);
        w.el().register_callback(EventType::Change, b.callback(|a, _| ctl_dirty(a)));
        b.choice_at_with("Blending", vec!["Override".into(), "Additive".into()], layer_blending, ctl_dirty);
        b.note("Mask (empty = all objects)");
        for (mi, m) in mask.iter().enumerate() {
            b.begin_row("am-param");
            b.btn(
                "-",
                move |a| {
                    if let Some(l) = layer_of(a)
                        && l.mask.try_remove(mi).is_some()
                    {
                        ctl_dirty(a);
                    }
                },
                "ed-mini",
            );
            b.text(if m.is_empty() { "(root)" } else { m }, "ed-cell ed-cell--grow");
            b.end();
        }
        // Mask entries come from the selected object (relative to the animator that uses this controller).
        fn anim_root(a: &EditorApp) -> Option<ObjectId> {
            let sel = a.selected_object()?;
            let scene = a.scene();
            let mut t = Some(sel);
            while let Some(g) = t {
                if scene
                    .get_component::<Animator>(g)
                    .is_some_and(|an| an.controller == a.graphs.animation_editor.ctl_ref)
                {
                    return Some(g);
                }
                t = scene.transform(g).parent();
            }
            None
        }
        let add_mask = b.btn(
            "+ Selected object",
            |a| {
                let (Some(r), Some(sel)) = (anim_root(a), a.selected_object()) else { return };
                let path = animation_path_of(&a.scene(), r, sel);
                if let Some(path) = path
                    && let Some(l) = layer_of(a)
                    && !l.mask.contains(&path)
                {
                    l.mask.push(path);
                    ctl_dirty(a);
                }
            },
            "ed-mini",
        );
        b.enable_if(add_mask, |a| anim_root(a).is_some());
        b.btn(
            "Delete Layer",
            |a| {
                let s = &mut a.graphs.animation_editor;
                if s.layer <= 0 {
                    return;
                }
                if let Some(c) = s.ctl.as_mut() {
                    c.layers.try_remove(s.layer as usize - 1);
                }
                s.layer = 0;
                s.sel_state = -1;
                s.sel_transition = -1;
                s.ctl_dirty = true;
            },
            "ed-mini",
        );
    }

    fn build_animator_params_block(&mut self, b: &mut Form<EditorApp>) {
        let Some(c) = self.graphs.animation_editor.ctl.clone() else { return };
        for (i, p) in c.params.iter().enumerate() {
            b.begin_row("am-param");
            b.text_in(
                "",
                move |a| param_of(a, i).map(|p| p.name.clone()).unwrap_or_default(),
                move |a, v| {
                    // Keep references in transitions consistent.
                    let Some(old) = param_of(a, i).map(|p| p.name.clone()) else { return };
                    if let Some(c) = a.graphs.animation_editor.ctl.as_mut() {
                        for t in &mut c.transitions {
                            for cnd in &mut t.conditions {
                                if cnd.param == old {
                                    cnd.param = v.clone();
                                }
                            }
                        }
                    }
                    if let Some(p) = param_of(a, i) {
                        p.name = v;
                    }
                    ctl_dirty(a);
                },
                false,
            );
            b.text(PARAM_TYPE_NAMES[p.ty.clamp(0, 3) as usize], "am-type");
            b.btn(
                "x",
                move |a| {
                    if let Some(c) = a.graphs.animation_editor.ctl.as_mut()
                        && c.params.try_remove(i).is_some()
                    {
                        ctl_dirty(a);
                    }
                },
                "ed-mini",
            );
            b.end();
            let get = move |a: &mut EditorApp| param_of(a, i).map_or(0.0, |p| p.default_value);
            let set = move |a: &mut EditorApp, v: f32| {
                if let Some(p) = param_of(a, i) {
                    p.default_value = v;
                }
                ctl_dirty(a);
            };
            let v = match p.ty {
                0 => b.number("", false, move |a| get(a) as f64, move |a, x| set(a, x as f32)).el(),
                1 => b.number("", true, move |a| get(a) as f64, move |a, x| set(a, x.round() as f32)).el(),
                _ => b.bool("", move |a| get(a) != 0.0, move |a, on| set(a, if on { 1.0 } else { 0.0 })).el(),
            };
            v.add_class("am-default");
        }
    }

    fn build_animator_details_ui(&mut self, f: &mut Form<EditorApp>) {
        use_animator_styles(f);
        let panel = f.begin_scroll("am-panel");
        panel.add_class("am-details");
        f.rebuilding(
            |a| {
                let s = &a.graphs.animation_editor;
                let Some(c) = &s.ctl else { return String::new() };
                let mut k = format!("{}|{}|{}|", s.layer, s.sel_transition, s.sel_state);
                if s.sel_transition >= 0
                    && let Some(t) = c.transitions.get(s.sel_transition as usize)
                {
                    k += &format!("{}>{}#{}", t.from, t.to, t.conditions.len());
                    k.extend(t.conditions.iter().map(|cnd| if cnd.mode >= 2 { '1' } else { '0' }));
                } else if s.sel_state >= 0
                    && let Some(st) = c.states.get(s.sel_state as usize)
                {
                    k += &format!("{}|{}|{}|{}", st.motion, st.tree.ty, st.tree.children.len(), st.clip);
                }
                k.extend(c.params.iter().map(|p| format!("|{}{}", p.name, p.ty)));
                k
            },
            |b, app| app.build_animator_details_block(b),
            "",
        );
        f.end();
    }

    fn build_animator_details_block(&mut self, b: &mut Form<EditorApp>) {
        let s = &self.graphs.animation_editor;
        let Some(c) = s.ctl.clone() else { return };
        let (st, si) = (s.sel_transition, s.sel_state);
        if st >= 0 && (st as usize) < c.transitions.len() {
            let ti = st as usize;
            let t = &c.transitions[ti];
            b.begin_row("");
            let from = if t.from.is_empty() { "Any State".to_string() } else { t.from.clone() };
            b.text(&format!("Transition: {from} -> {}", t.to), "ed-header ed-cell--grow");
            b.btn(
                "Delete",
                move |a| {
                    if let Some(c) = a.graphs.animation_editor.ctl.as_mut() {
                        c.transitions.try_remove(ti);
                    }
                    a.graphs.animation_editor.sel_transition = -1;
                    ctl_dirty(a);
                },
                "ed-mini",
            );
            b.end();
            b.bool(
                "Has Exit Time",
                move |a| transition_of(a, ti).is_some_and(|t| t.has_exit_time),
                move |a, v| {
                    if let Some(t) = transition_of(a, ti) {
                        t.has_exit_time = v;
                    }
                    ctl_dirty(a);
                },
            );
            let exit = b.float_at_with(
                "Exit Time",
                lens_f!(|a| transition_of(a, ti).map(|t| &mut t.exit_time)),
                0.0,
                10.0,
                ctl_dirty,
            );
            b.enable_if(exit, move |a| transition_of(a, ti).is_some_and(|t| t.has_exit_time));
            b.float_at_with(
                "Duration (s)",
                lens_f!(|a| transition_of(a, ti).map(|t| &mut t.duration)),
                0.0,
                10.0,
                ctl_dirty,
            );
            b.begin_row("");
            b.text("Conditions", "ed-header ed-cell--grow");
            b.btn(
                "+ Condition",
                move |a| {
                    let Some(p0) = a.graphs.animation_editor.ctl.as_ref().and_then(|c| c.params.first()).cloned()
                    else {
                        return;
                    };
                    let mode = if p0.ty == 0 || p0.ty == 1 { 2 } else { 0 };
                    if let Some(t) = transition_of(a, ti) {
                        t.conditions.push(AnimCondition { param: p0.name, mode, ..Default::default() });
                    }
                    ctl_dirty(a);
                },
                "ed-mini",
            );
            b.end();
            for i in 0..t.conditions.len() {
                b.begin_row("am-cond");
                b.choice(
                    "",
                    |a| param_names(a, false),
                    move |a| {
                        let cur = condition_of(a, ti, i).map(|c| c.param.clone()).unwrap_or_default();
                        param_names(a, false).iter().position(|n| *n == cur).map_or(-1, |x| x as i32)
                    },
                    move |a, k| {
                        let names = param_names(a, false);
                        if let Some(n) = names.get(k.max(0) as usize).filter(|_| k >= 0)
                            && let Some(cnd) = condition_of(a, ti, i)
                        {
                            cnd.param = n.clone();
                            ctl_dirty(a);
                        }
                    },
                );
                b.choice(
                    "",
                    |_| COND_NAMES.map(String::from).to_vec(),
                    move |a| condition_of(a, ti, i).map_or(0, |c| c.mode),
                    move |a, m| {
                        if let Some(cnd) = condition_of(a, ti, i) {
                            cnd.mode = m;
                        }
                        ctl_dirty(a);
                    },
                );
                let thr = b.float_at_with(
                    "",
                    lens_f!(|a| condition_of(a, ti, i).map(|c| &mut c.threshold)),
                    0.0,
                    0.0,
                    ctl_dirty,
                );
                b.show_if(thr, move |a| condition_of(a, ti, i).is_some_and(|c| c.mode >= 2));
                b.btn(
                    "x",
                    move |a| {
                        if let Some(t) = transition_of(a, ti)
                            && t.conditions.try_remove(i).is_some()
                        {
                            ctl_dirty(a);
                        }
                    },
                    "ed-mini",
                );
                b.end();
            }
        } else if si >= 0 && (si as usize) < c.states.len() {
            let si = si as usize;
            let state = &c.states[si];
            b.header("State");
            b.text_in(
                "Name",
                move |a| state_of(a, si).map(|s| s.name.clone()).unwrap_or_default(),
                move |a, v| {
                    let Some(c) = a.graphs.animation_editor.ctl.as_mut() else { return };
                    let Some(s) = c.states.get_mut(si) else { return };
                    let old = std::mem::replace(&mut s.name, v.clone());
                    for t in &mut c.transitions {
                        if t.from == old {
                            t.from = v.clone();
                        }
                        if t.to == old {
                            t.to = v.clone();
                        }
                    }
                    if c.default_state == old {
                        c.default_state = v;
                    }
                    ctl_dirty(a);
                },
                false,
            );
            b.choice(
                "Motion",
                |_| vec!["Clip".into(), "Blend Tree".into()],
                move |a| state_of(a, si).map_or(0, |s| s.motion),
                move |a, m| {
                    if let Some(s) = state_of(a, si) {
                        s.motion = m;
                    }
                    ctl_dirty(a);
                },
            );
            if state.motion == 0 {
                self.asset_field(
                    b,
                    "Clip",
                    move |a| state_of(a, si).map(|s| s.clip.clone()).unwrap_or_default(),
                    move |a, v| {
                        if let Some(s) = state_of(a, si) {
                            s.clip = v;
                        }
                        ctl_dirty(a);
                    },
                    "AnimationClip",
                );
            } else {
                let tree = &state.tree;
                b.choice(
                    "Blend Type",
                    |_| vec!["1D".into(), "2D Freeform".into()],
                    move |a| state_of(a, si).map_or(0, |s| s.tree.ty),
                    move |a, t| {
                        if let Some(s) = state_of(a, si) {
                            s.tree.ty = t;
                        }
                        ctl_dirty(a);
                    },
                );
                let param_field = |b: &mut Form<EditorApp>, label: &str, y: bool| {
                    let field = move |a: &mut EditorApp| -> Option<String> {
                        state_of(a, si).map(|s| if y { s.tree.param_y.clone() } else { s.tree.param_x.clone() })
                    };
                    b.choice(
                        label,
                        |a| param_names(a, true),
                        move |a| {
                            let cur = field(a).unwrap_or_default();
                            param_names(a, true).iter().position(|n| *n == cur).map_or(-1, |x| x as i32)
                        },
                        move |a, k| {
                            let names = param_names(a, true);
                            if let Some(n) = names.get(k.max(0) as usize).filter(|_| k >= 0).cloned()
                                && let Some(s) = state_of(a, si)
                            {
                                if y {
                                    s.tree.param_y = n;
                                } else {
                                    s.tree.param_x = n;
                                }
                                ctl_dirty(a);
                            }
                        },
                    );
                };
                param_field(b, if tree.ty == 0 { "Parameter" } else { "Parameter X" }, false);
                if tree.ty == 1 {
                    param_field(b, "Parameter Y", true);
                }
                for ci in 0..tree.children.len() {
                    b.begin_row("am-cond");
                    b.btn(
                        "-",
                        move |a| {
                            if let Some(s) = state_of(a, si)
                                && s.tree.children.try_remove(ci).is_some()
                            {
                                ctl_dirty(a);
                            }
                        },
                        "ed-mini",
                    );
                    self.asset_field(
                        b,
                        "",
                        move |a| child_of(a, si, ci).map(|c| c.clip.clone()).unwrap_or_default(),
                        move |a, v| {
                            if let Some(c) = child_of(a, si, ci) {
                                c.clip = v;
                            }
                            ctl_dirty(a);
                        },
                        "AnimationClip",
                    );
                    if tree.ty == 0 {
                        b.float_at_with(
                            "",
                            lens_f!(|a| child_of(a, si, ci).map(|c| &mut c.threshold)),
                            0.0,
                            0.0,
                            ctl_dirty,
                        );
                    } else {
                        json_vector_field(
                            b,
                            "",
                            2,
                            move |a| child_of(a, si, ci).map_or([0.0; 4], |c| [c.position.x, c.position.y, 0.0, 0.0]),
                            move |a, v| {
                                if let Some(c) = child_of(a, si, ci) {
                                    c.position = Vec2::new(v[0], v[1]);
                                }
                                ctl_dirty(a);
                            },
                        );
                    }
                    b.float_at_with("x", lens_f!(|a| child_of(a, si, ci).map(|c| &mut c.speed)), 0.01, 10.0, ctl_dirty);
                    b.end();
                }
                b.btn(
                    "+ Add Motion",
                    move |a| {
                        if let Some(s) = state_of(a, si) {
                            let threshold = s.tree.children.last().map_or(0.0, |c| c.threshold + 1.0);
                            s.tree.children.push(BlendChild { threshold, ..Default::default() });
                        }
                        ctl_dirty(a);
                    },
                    "ed-mini",
                );
                // Live weights for the parameter defaults.
                b.dyn_text(
                    move |a| {
                        let Some(c) = a.graphs.animation_editor.ctl.as_ref() else { return String::new() };
                        let Some(s) = c.states.get(si) else { return String::new() };
                        if s.tree.children.is_empty() {
                            return String::new();
                        }
                        let value = |n: &str| c.find_param(n).map_or(0.0, |i| c.params[i].default_value);
                        let w = blend_weights(&s.tree, value(&s.tree.param_x), value(&s.tree.param_y));
                        let mut txt = "Weights at defaults:".to_string();
                        txt.extend(w.iter().map(|x| format!(" {x:.2}")));
                        txt
                    },
                    "ed-note",
                );
            }
            b.float_at_with("Speed", lens_f!(|a| state_of(a, si).map(|s| &mut s.speed)), -4.0, 4.0, ctl_dirty);
            let edit = b.btn(
                "Edit Clip",
                move |a| {
                    let Some(clip) = state_of(a, si).map(|s| s.clip.clone()) else { return };
                    let path = a.db().path_from_ref(&clip);
                    if !path.is_empty() {
                        a.open_clip_in_editor(&path);
                    }
                },
                "",
            );
            b.show_if(edit, move |a| state_of(a, si).is_some_and(|s| s.motion == 0 && !s.clip.is_empty()));
        } else {
            b.note("Right-click the canvas to create a state. Right-click a state to make transitions.");
            b.note("Select a transition arrow to edit its conditions (Delete removes it).");
        }
    }
}
