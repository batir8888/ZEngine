//! The Shader Graph editor (C++ `ShaderGraphWindow.cpp`, FR-GFX-06): node canvas (pan, zoom, connect, move, select
//! by area, delete, inline input defaults, groups, minimap), blackboard (graph settings, properties, keywords), node
//! and group inspector, main / node previews rendered with the renderer, its own undo stack, and the generated code
//! window. Opens .shadergraph and .shadersubgraph assets; saves them with 2-space indentation like the C++ editor.
//!
//! Automation: `"create-graph:<sub|unlit|lit>"`, `"graph-add:<type>|x y"`, "graph-connect:a b c d",
//! `"graph-preview:<node>"`, `"graph-select:<nodes>"`, `"graph-group:<nodes>"`, `"graph-zoom:<z>"`, "graph-frame",
//! "graph-save" (`"open-graph:<path>"` is in `automation`).

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, OnceLock};

use serde_json::json;
use zengine_assets::{AssetDatabase, Material};
use zengine_core::{Json, files};
use zengine_math::{Color, Mat4, Quat, Vec2, Vec3};
use zengine_render::ViewParams;
use zengine_render::shader::{PropertyType, ShaderAsset};
use zengine_render::shadergraph::{
    SGGroup, SGKeyword, SGNode, SGPort, SGProperty, ShaderGraph, database_loader, generate_shader,
    shader_graph_node_types,
};
use zengine_scene::Scene;
use zengine_scene::components::{Light, MeshRenderer};
use zengine_ui::uitk::{Cursor, Element, Key, MenuItem, StyleSheet};

use crate::timeline_uitk::{f32_json, json_color_field, json_floats, json_vector_field};
use zengine_editor_core::app::EditorApp;
use zengine_editor_core::form::Form;
use zengine_editor_core::gui;
use zengine_editor_core::host::DragPayload;
use zengine_editor_core::imtk::ui;
use zengine_editor_core::menu;
use zengine_editor_core::panels::canvas_uitk::Canvas;

const NODE_WIDTH: f32 = 190.0;
const TITLE_H: f32 = 22.0;
const ROW_H: f32 = 20.0;
/// Groups: the margin around their nodes and the title bar (graph units).
const GROUP_PAD: f32 = 16.0;
const GROUP_TITLE_H: f32 = 24.0;
const MIN_ZOOM: f32 = 0.25;
const MAX_ZOOM: f32 = 2.0;
const MINIMAP_W: f32 = 180.0;
const MINIMAP_H: f32 = 120.0;
const MAIN_SHADER_REF: &str = "5ead0000000000000000000000000001";
const MAIN_MATERIAL_REF: &str = "5ead0000000000000000000000000002";
const NODE_SHADER_REF: &str = "5ead0000000000000000000000000003";
const NODE_MATERIAL_REF: &str = "5ead0000000000000000000000000004";
const SG_TYPES: [&str; 6] = ["Float", "Range", "Int", "Color", "Vector", "Texture"];
const PROP_TYPES: [PropertyType; 6] = [
    PropertyType::Float,
    PropertyType::Range,
    PropertyType::Int,
    PropertyType::Color,
    PropertyType::Vector,
    PropertyType::Texture,
];

fn prop_type_index(t: PropertyType) -> usize {
    PROP_TYPES.iter().position(|p| *p == t).unwrap_or(0)
}

pub use zengine_editor_core::panels::shader_graph_window::State;

/// The frame of a group around its nodes (graph units): their bounds, a margin and the title bar.
fn group_rect_indexed(
    g: &ShaderGraph,
    group: &SGGroup,
    infos: &[NodeInfo],
    node_idx: &HashMap<i32, usize>,
) -> Option<(Vec2, Vec2)> {
    let mut out: Option<(Vec2, Vec2)> = None;
    for &nid in &group.nodes {
        let Some(&idx) = node_idx.get(&nid) else { continue };
        let n = &g.nodes[idx];
        let ni = &infos[idx];
        let (a, b) = (Vec2::new(n.x, n.y), Vec2::new(n.x + NODE_WIDTH, n.y + ni.height));
        out = Some(match out {
            None => (a, b),
            Some((lo, hi)) => (Vec2::new(lo.x.min(a.x), lo.y.min(a.y)), Vec2::new(hi.x.max(b.x), hi.y.max(b.y))),
        });
    }
    let (a, b) = out?;
    Some((a - Vec2::new(GROUP_PAD, GROUP_PAD + GROUP_TITLE_H), b + Vec2::new(GROUP_PAD, GROUP_PAD)))
}

/// The bounds of the nodes `ids` (all without), graph units.
fn nodes_bounds(g: &ShaderGraph, infos: &[NodeInfo], ids: Option<&[i32]>) -> Option<(Vec2, Vec2)> {
    let mut out: Option<(Vec2, Vec2)> = None;
    for (n, ni) in g.nodes.iter().zip(infos) {
        if ids.is_some_and(|ids| !ids.contains(&n.id)) {
            continue;
        }
        let (a, b) = (Vec2::new(n.x, n.y), Vec2::new(n.x + NODE_WIDTH, n.y + ni.height));
        out = Some(match out {
            None => (a, b),
            Some((lo, hi)) => (Vec2::new(lo.x.min(a.x), lo.y.min(a.y)), Vec2::new(hi.x.max(b.x), hi.y.max(b.y))),
        });
    }
    out
}

/// Pans and zooms so that the nodes `ids` fill a canvas of `size` (zoom at most 1).
fn frame_nodes(s: &mut State, ids: &[i32], infos: &[NodeInfo], size: Vec2) {
    let Some((lo, hi)) = nodes_bounds(&s.graph, infos, Some(ids)) else { return };
    let margin = 40.0;
    let k = ((size.x - margin * 2.0) / (hi.x - lo.x).max(1.0)).min((size.y - margin * 2.0) / (hi.y - lo.y).max(1.0));
    s.zoom = k.clamp(MIN_ZOOM, 1.0);
    s.pan = size * 0.5 - (lo + hi) * 0.5 * s.zoom;
}

/// The minimap's box (screen), where it draws the graph (`at` is graph point `lo`) and its scale.
struct Minimap {
    a: Vec2,
    b: Vec2,
    at: Vec2,
    lo: Vec2,
    k: f32,
}

impl Minimap {
    fn at_graph(&self, p: Vec2) -> Vec2 {
        self.at + (p - self.lo) * self.k
    }
}

fn category_color(ty: &str) -> gui::Col32 {
    static COLORS: OnceLock<HashMap<&'static str, gui::Col32>> = OnceLock::new();
    let map = COLORS.get_or_init(|| {
        shader_graph_node_types()
            .iter()
            .map(|t| {
                let c = match t.category.as_str() {
                    "Input" => gui::rgba(60, 120, 70, 255),
                    "Texture" => gui::rgba(110, 70, 140, 255),
                    "Math" => gui::rgba(55, 90, 150, 255),
                    "Channel" => gui::rgba(150, 100, 40, 255),
                    "Procedural" => gui::rgba(40, 120, 120, 255),
                    _ => gui::rgba(90, 90, 100, 255),
                };
                (t.node_type.as_str(), c)
            })
            .collect()
    });
    map.get(ty).copied().unwrap_or_else(|| gui::rgba(150, 60, 60, 255))
}

fn port_color(dims: i32) -> gui::Col32 {
    match dims {
        0 => gui::rgba(220, 120, 220, 255),
        1 => gui::rgba(130, 200, 255, 255),
        2 => gui::rgba(140, 230, 140, 255),
        3 => gui::rgba(250, 230, 120, 255),
        4 => gui::rgba(250, 160, 200, 255),
        _ => gui::rgba(200, 200, 200, 255),
    }
}

fn pstr(n: &SGNode, k: &str, def: &str) -> String {
    n.params.get(k).and_then(Json::as_str).unwrap_or(def).to_string()
}

pub fn node_title(g: &ShaderGraph, n: &SGNode, db: &AssetDatabase) -> String {
    match n.node_type.as_str() {
        "Master" => format!("{} Output", g.target),
        "SubgraphOutput" => "Sub Graph Output".into(),
        "Property" => pstr(n, "property", "Property"),
        "Keyword" => format!("Keyword {}", pstr(n, "keyword", "?")),
        "Custom Function" => pstr(n, "function", "Custom Function"),
        "SubGraph" => {
            let p = db.path_from_ref(&pstr(n, "asset", ""));
            if p.is_empty() {
                "Sub Graph".into()
            } else {
                std::path::Path::new(&p).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
            }
        }
        t => t.to_string(),
    }
}

/// What the canvas knows of a node this frame (ports depend on the graph and sub graph assets).
struct NodeInfo {
    ins: Vec<SGPort>,
    outs: Vec<SGPort>,
    title: String,
    height: f32,
}

fn node_infos(g: &ShaderGraph, db: &AssetDatabase) -> Vec<NodeInfo> {
    let loader = database_loader(db);
    g.nodes
        .iter()
        .map(|n| {
            let (ins, outs) = (g.inputs(n, &loader), g.outputs(n, &loader));
            let rows = ins.len().max(outs.len()).max(1);
            NodeInfo { title: node_title(g, n, db), height: TITLE_H + rows as f32 * ROW_H + 6.0, ins, outs }
        })
        .collect()
}

/// The inline default field of an unconnected input: its span and values.
#[derive(Default)]
struct Field {
    x0: f32,
    x1: f32,
    y: f32,
    dims: i32,
    v: [f32; 4],
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hit {
    None,
    Title,
    Body,
    In,
    Out,
    Field,
    Group,
    Minimap,
}

pub(crate) trait ShaderGraphExt {
    fn open_shader_graph(&mut self, path: &str);
    fn save_shader_graph(&mut self);
    fn graph_commit(&mut self);
    fn create_graph_node(&mut self, created: &str);
    fn open_add_node_menu(&mut self);
    fn render_graph_preview(&mut self, node: bool, size: u32);
    fn draw_shader_graph_window(&mut self);
    fn draw_shader_graph_content(&mut self);
    fn draw_graph_canvas(&mut self, dl: &mut Canvas, delete: &mut Vec<i32>, open_add: &mut bool) -> bool;
    fn shader_graph_test_command(&mut self, c: &str) -> bool;
    fn build_shader_graph_toolbar_ui(&mut self, f: &mut Form<EditorApp>);
    fn build_shader_graph_blackboard_ui(&mut self, f: &mut Form<EditorApp>);
    fn build_blackboard_block(&mut self, b: &mut Form<EditorApp>);
    fn build_shader_graph_inspector_ui(&mut self, f: &mut Form<EditorApp>);
    fn graph_render_error(&self) -> String;
    fn build_graph_inspector_block(&mut self, b: &mut Form<EditorApp>);
    fn build_shader_code_ui(&mut self, f: &mut Form<EditorApp>);
    fn draw_shader_graph_previews(&mut self);
    fn create_shader_graph_asset(&mut self, folder: &str, subgraph: bool, target: &str) -> String;
}

// ------------------------------------------------------------------ UI Toolkit panels

const GRAPH_USS: &str = r#"
.sg-bar { flex-direction: row; align-items: center; flex-grow: 1; padding: 0 4px; background-color: var(--bg-header); }
.sg-bar .unity-button { min-height: 18px; margin: 0 2px; padding: 0 8px; flex-shrink: 0; }
.sg-bar .unity-toggle { margin: 0 6px 0 4px; flex-grow: 0; flex-shrink: 0; }
.sg-bar .unity-toggle .unity-toggle__input { flex-grow: 0; }
.sg-path { color: var(--text-label); padding: 0 8px 0 2px; flex-shrink: 1; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.sg-panel { flex-grow: 1; background-color: var(--bg-chrome); border-width: 1px; border-color: var(--line); }
.sg-panel .unity-base-field__label { width: 80px; min-width: 50px; }
.sg-title { -unity-font-style: bold; padding: 6px 4px 2px 4px; color: var(--text); border-bottom-width: 1px; border-color: var(--line-strong); margin-bottom: 3px; }
.sg-row { flex-direction: row; align-items: center; flex-shrink: 0; margin: 1px 0; }
.sg-row > .unity-base-field { flex-grow: 1; flex-shrink: 1; min-width: 30px; margin: 0 2px; }
.sg-row .unity-base-field__label { width: auto; min-width: 0; }
.sg-row .unity-toggle { flex-grow: 0; }
.sg-error { color: var(--error); white-space: normal; padding: 2px 4px; }
.sg-body .unity-text-input { min-height: 110px; }
.sg-code { flex-grow: 1; background-color: var(--bg-chrome); }
.sg-code__text { white-space: pre; padding: 4px; }
"#;

thread_local! {
    static GRAPH_SHEET: std::rc::Rc<StyleSheet> = StyleSheet::parse(GRAPH_USS, "builtin:shadergraph.uss");
}

fn use_graph_styles(f: &Form<EditorApp>) {
    f.root().add_style_sheet(GRAPH_SHEET.with(|s| s.clone()));
}

/// Property `i` of the graph.
fn prop(a: &mut EditorApp, i: usize) -> Option<&mut SGProperty> {
    a.graphs.shader_graph_window.graph.properties.get_mut(i)
}

/// Node `id` of the graph.
fn node(a: &mut EditorApp, id: i32) -> Option<&mut SGNode> {
    a.graphs.shader_graph_window.graph.find_mut(id)
}

fn edit(a: &mut EditorApp) {
    a.graphs.shader_graph_window.value_edit = true;
}

// Entry points other modules call (Project window).

pub fn open_shader_graph(app: &mut EditorApp, path: &str) {
    <EditorApp as ShaderGraphExt>::open_shader_graph(app, path);
}
pub fn save_shader_graph(app: &mut EditorApp) {
    <EditorApp as ShaderGraphExt>::save_shader_graph(app);
}
pub fn graph_commit(app: &mut EditorApp) {
    <EditorApp as ShaderGraphExt>::graph_commit(app);
}
pub fn create_graph_node(app: &mut EditorApp, created: &str) {
    <EditorApp as ShaderGraphExt>::create_graph_node(app, created);
}
pub fn draw_shader_graph_window(app: &mut EditorApp) {
    <EditorApp as ShaderGraphExt>::draw_shader_graph_window(app);
}
pub fn shader_graph_test_command(app: &mut EditorApp, c: &str) -> bool {
    <EditorApp as ShaderGraphExt>::shader_graph_test_command(app, c)
}
pub fn create_shader_graph_asset(app: &mut EditorApp, folder: &str, subgraph: bool, target: &str) -> String {
    <EditorApp as ShaderGraphExt>::create_shader_graph_asset(app, folder, subgraph, target)
}

impl ShaderGraphExt for EditorApp {
    fn open_shader_graph(&mut self, path: &str) {
        let file = self.db().absolute_path(path);
        let g = files::read_text_file(&file)
            .ok()
            .and_then(|t| serde_json::from_str::<Json>(&t).ok())
            .and_then(|j| ShaderGraph::from_json(&j));
        let Some(g) = g else {
            self.set_status(&format!("Not a shader graph: {path}"), 0);
            return;
        };
        if self.graphs.shader_graph_window.dirty && self.graphs.shader_graph_window.path != path {
            self.save_shader_graph();
        }
        let canvas = std::mem::take(&mut self.graphs.shader_graph_window.canvas);
        let drag_installed = self.graphs.shader_graph_window.drag_installed;
        let saved = g.to_json();
        self.graphs.shader_graph_window = State {
            open: true,
            path: path.to_string(),
            graph: g,
            last_saved: saved,
            version: 1,
            canvas,
            drag_installed,
            ..Default::default()
        };
        self.pending_focus_window = "Shader Graph".into();
    }

    fn save_shader_graph(&mut self) {
        let s = &self.graphs.shader_graph_window;
        if s.path.is_empty() {
            return;
        }
        let file = self.db().absolute_path(&s.path);
        let j = s.graph.to_json();
        if files::write_text_file(&file, &(zengine_editor_core::json_dump(&j, 2) + "\n")).is_ok() {
            let s = &mut self.graphs.shader_graph_window;
            s.dirty = false;
            s.last_saved = j;
            let msg = format!("Saved {}", s.path);
            self.set_status(&msg, 0);
        }
    }

    /// One undo step of the graph (the state before is kept).
    fn graph_commit(&mut self) {
        let s = &mut self.graphs.shader_graph_window;
        s.undo.push(std::mem::take(&mut s.last_state));
        if s.undo.len() > 100 {
            s.undo.remove(0);
        }
        s.redo.clear();
        s.last_state = s.graph.to_json();
        s.dirty = true;
        s.version += 1;
    }

    /// Adds a node chosen in the add-node menu ("Type" or "Property:`<name>`") at `add_at`, connected to the dragged
    /// output when there is one.
    fn create_graph_node(&mut self, created: &str) {
        let e = self.engine.clone();
        let db = e.db().borrow();
        let loader = database_loader(&db);
        let s = &mut self.graphs.shader_graph_window;
        let ty = if created.starts_with("Property:") { "Property" } else { created };
        let id = s.graph.add_node(ty, s.add_at.x, s.add_at.y);
        let n = s.graph.find_mut(id).expect("added");
        if ty == "Property" {
            n.params["property"] = json!(&created[9..]);
        }
        if ty == "Custom Function" {
            n.params = json!({"function": "MyFunction", "mode": "String", "body": "Out = In;",
                "inputs": [{"name": "In", "dims": 3}], "outputs": [{"name": "Out", "dims": 3}]});
        }
        let has_inputs = !s.graph.inputs(s.graph.find(id).expect("added"), &loader).is_empty();
        if s.connect_from_node >= 0 && has_inputs {
            s.graph.connect(s.connect_from_node, s.connect_from_port, id, 0, &loader);
        }
        s.connect_from_node = -1;
        s.select_node(id);
        drop(loader);
        drop(db);
        self.graph_commit();
    }

    fn open_add_node_menu(&mut self) {
        let nodes = ["Input", "Texture", "Math", "Channel", "Procedural", "Utility"].into_iter().flat_map(|cat| {
            shader_graph_node_types()
                .iter()
                .filter(move |t| t.category == cat)
                .map(move |t| (format!("{cat} / {}", t.node_type), json!(t.node_type)))
        });
        let properties = self.graphs.shader_graph_window.graph.properties.iter();
        let items: Vec<(String, Json)> = nodes
            .chain(properties.map(|p| (format!("Property / {}", p.name), json!(format!("Property:{}", p.name)))))
            .collect();
        self.open_search_list(
            items,
            |a, v| {
                if let Some(s) = v.as_str() {
                    a.create_graph_node(s);
                }
            },
            gui::mouse_pos(),
            300.0,
        );
    }

    /// Renders the graph (or the previewed node's output) on a sphere (`node`: the node preview).
    fn render_graph_preview(&mut self, node: bool, size: u32) {
        const RECOMPILE_DEBOUNCE_SECS: f64 = 0.12;
        let e = self.engine.clone();
        let Some(r) = self.renderer.as_mut() else { return };
        let s = &mut self.graphs.shader_graph_window;
        let (shader_ref, mat_ref) =
            if node { (NODE_SHADER_REF, NODE_MATERIAL_REF) } else { (MAIN_SHADER_REF, MAIN_MATERIAL_REF) };
        let built = if node { s.node_preview_version } else { s.main_preview_version };
        let mat_built = if node { s.node_material_version } else { s.main_material_version };
        let key = s.preview_node * 16 + s.preview_port;
        let need_compile = built != s.version || (node && s.node_preview_key != key);
        let dragging = gui::is_mouse_down(0);
        let now = gui::get_time();
        let allow_compile = !dragging
            || built == 0
            || (node && s.node_preview_key != key)
            || now - s.last_compile_time >= RECOMPILE_DEBOUNCE_SECS;
        if need_compile && allow_compile {
            if node {
                s.node_preview_version = s.version;
                s.node_preview_key = key;
            } else {
                s.main_preview_version = s.version;
            }
            s.last_compile_time = now;
            let path = format!("{}{}", s.path, if node { "#node" } else { "#main" });
            let out = {
                let db = e.db().borrow();
                let loader = database_loader(&db);
                let pn = if node { Some(s.preview_node) } else { None };
                generate_shader(&s.graph, "Preview", &path, pn, s.preview_port, &loader)
            };
            let mut sh = ShaderAsset::parse(&out.shader_text, &path);
            sh.errors.extend(out.errors.iter().cloned());
            if !node {
                s.code = out.shader_text;
                s.errors = out.errors;
                for err in &sh.errors {
                    if !s.errors.contains(err) {
                        s.errors.push(err.clone());
                    }
                }
            }
            let version = s.version * 2 + node as u64 + ((s.preview_node.max(0) as u64) << 32);
            r.shaders().register_transient(shader_ref, Some(Arc::new(sh)), version);
            if node {
                s.node_material_version = 0;
            } else {
                s.main_material_version = 0;
            }
        }
        // Property value edits update the transient Material uniforms live without recompiling HLSL.
        if (need_compile && allow_compile) || mat_built != s.material_version {
            if node {
                s.node_material_version = s.material_version;
            } else {
                s.main_material_version = s.material_version;
            }
            let mut m =
                Material { shader: shader_ref.into(), keywords: s.preview_keywords.clone(), ..Default::default() };
            let mut props = serde_json::Map::new();
            for p in &s.graph.properties {
                if p.prop_type == PropertyType::Texture {
                    continue;
                }
                props.insert(p.name.clone(), Json::Array(p.value.iter().map(|v| f32_json(*v)).collect()));
            }
            m.shader_properties = Json::Object(props);
            e.db().borrow_mut().register_transient_material(mat_ref, Some(Arc::new(m)));
        }
        let compiled_ver = if node { s.node_preview_version } else { s.main_preview_version };
        let mat_ver = if node { s.node_material_version } else { s.main_material_version };
        let db_epoch = e.db().borrow().resolve_epoch();
        let render_sig = {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (
                size,
                s.yaw.to_bits(),
                s.pitch.to_bits(),
                compiled_ver,
                mat_ver,
                if node { key } else { 0 },
                db_epoch,
                &s.preview_keywords,
            )
                .hash(&mut h);
            h.finish().max(1)
        };
        let rt_slot = if node { &mut s.node_rt } else { &mut s.main_rt };
        let last_sig = if node { &mut s.node_preview_render_sig } else { &mut s.main_preview_render_sig };
        if rt_slot.as_ref().is_some_and(|t| t.width == size && t.height == size) && *last_sig == render_sig {
            return;
        }
        *last_sig = render_sig;
        let scene = s.preview_scene.get_or_insert_with(|| {
            let mut sc = Scene::new();
            let light = sc.create("Light", None);
            if let Some(c) = sc.add_component(light, "Light")
                && let Some(l) = sc.get_as_mut::<Light>(c)
            {
                l.light_type = 0;
            }
            sc.transform_mut(light).local_rotation = Quat::euler(Vec3::new(40.0, -35.0, 0.0));
            let ball = sc.create("Ball", None);
            if let Some(c) = sc.add_component(ball, "MeshRenderer")
                && let Some(mr) = sc.get_as_mut::<MeshRenderer>(c)
            {
                mr.mesh = "builtin:Sphere".into();
            }
            sc
        });
        if let Some(ball) = scene.find_by_name("Ball")
            && let Some(mr) = scene.get_component_mut::<MeshRenderer>(ball)
        {
            mr.material = mat_ref.into();
            mr.keywords = s.preview_keywords.clone();
        }
        match rt_slot {
            Some(t) => {
                if t.width != size || t.height != size {
                    r.resize_render_target(t, size, size);
                }
            }
            None => *rt_slot = Some(r.create_render_target(size, size)),
        }
        let fwd = Quat::euler(Vec3::new(s.pitch, s.yaw, 0.0)).rotate(Vec3::new(0.0, 0.0, 1.0));
        let cam = fwd * -2.4;
        let vp = ViewParams {
            camera_pos: cam,
            view: Mat4::look_at_lh(cam, Vec3::ZERO, Vec3::new(0.0, 1.0, 0.0)),
            proj: Mat4::perspective_fov_lh(40.0 * zengine_math::DEG2RAD, 1.0, 0.1, 20.0),
            clear_color: Color::rgba(0.14, 0.15, 0.17, 1.0),
            use_skybox: false,
            draw_debug_lines: false,
            ..Default::default()
        };
        let keep = *r.stats();
        let rt = rt_slot.as_mut().expect("target");
        r.render_scene(&mut e.db().borrow_mut(), scene, &vp, rt);
        r.restore_stats(keep);
    }

    fn draw_shader_graph_window(&mut self) {
        self.dock_window(
            "Shader Graph###ShaderGraph",
            Vec2::new(1200.0, 720.0),
            |a| &mut a.graphs.shader_graph_window.open,
            |app| app.draw_shader_graph_content(),
        );
        if self.graphs.shader_graph_window.show_code {
            self.dock_window(
                "Generated Shader Code",
                Vec2::new(640.0, 560.0),
                |a| &mut a.graphs.shader_graph_window.show_code,
                |app| app.toolkit_window("Generated Shader Code", |f, a| a.build_shader_code_ui(f), None, 0.0, 0.0),
            );
        }
        // Closing keeps the work.
        if !self.graphs.shader_graph_window.open && self.graphs.shader_graph_window.dirty {
            self.save_shader_graph();
        }
    }

    fn draw_shader_graph_content(&mut self) {
        if self.graphs.shader_graph_window.last_state.is_null() {
            self.graphs.shader_graph_window.last_state = self.graphs.shader_graph_window.graph.to_json();
        }
        let focused = gui::is_window_focused();
        let io = gui::io();

        // ---- toolbar: a UI Toolkit strip
        self.toolkit_window("Shader Graph Toolbar", |f, a| a.build_shader_graph_toolbar_ui(f), None, 24.0, 0.0);
        if focused && io.key_ctrl && gui::is_key_pressed(gui::letter('S'), false) {
            self.save_shader_graph();
        }
        let s = &mut self.graphs.shader_graph_window;
        if focused && io.key_ctrl && gui::is_key_pressed(gui::letter('Z'), false) && !io.want_text_input {
            s.want_undo = true;
        }
        if focused && io.key_ctrl && gui::is_key_pressed(gui::letter('Y'), false) && !io.want_text_input {
            s.want_redo = true;
        }
        if s.want_undo
            && let Some(prev) = s.undo.pop()
        {
            s.redo.push(s.graph.to_json());
            if let Some(g) = ShaderGraph::from_json(&prev) {
                s.graph = g;
            }
            s.last_state = s.graph.to_json();
            s.dirty = true;
            s.version += 1;
        }
        if s.want_redo
            && let Some(next) = s.redo.pop()
        {
            s.undo.push(s.graph.to_json());
            if let Some(g) = ShaderGraph::from_json(&next) {
                s.graph = g;
            }
            s.last_state = s.graph.to_json();
            s.dirty = true;
            s.version += 1;
        }
        s.want_undo = false;
        s.want_redo = false;

        // ---- blackboard
        let at = gui::cursor_screen_pos();
        let h = gui::content_region_avail().y;
        self.toolkit_window("Shader Graph Blackboard", |f, a| a.build_shader_graph_blackboard_ui(f), None, h, 250.0);
        if !self.graphs.shader_graph_window.drag_installed
            && let Some(host) = self.uitk_windows.get_mut("Shader Graph Blackboard").and_then(|w| w.host_mut())
        {
            // Properties drag onto the canvas to create Property nodes.
            self.graphs.shader_graph_window.drag_installed = true;
            host.drag_source = Some(Box::new(|pressed: Element| -> Option<DragPayload> {
                let mut e = Some(pressed);
                while let Some(x) = e {
                    if let Some(name) = x.user_value("sgProperty").and_then(|v| v.as_str().map(str::to_string)) {
                        let mut data = name.as_bytes().to_vec();
                        data.push(0);
                        return Some(gui::Payload { ty: "SG_PROPERTY".into(), data, label: name });
                    }
                    e = x.parent();
                }
                None
            }));
        }
        gui::set_cursor_screen_pos(Vec2::new(at.x + 258.0, at.y));

        // ---- canvas
        let right_w = 290.0;
        let avail = gui::content_region_avail();
        let canvas_at = gui::cursor_screen_pos();
        let canvas_w = (avail.x - right_w - 8.0).max(100.0);
        let mut delete = Vec::new();
        let mut open_add = false;
        let mut changed = false;
        let mut canvas = std::mem::take(&mut self.graphs.shader_graph_window.canvas);
        canvas.draw("##canvas", Vec2::new(canvas_w, avail.y), |dl| {
            changed = self.draw_graph_canvas(dl, &mut delete, &mut open_add);
        });
        self.graphs.shader_graph_window.canvas = canvas;
        if open_add {
            self.open_add_node_menu();
        }
        if !delete.is_empty() {
            let s = &mut self.graphs.shader_graph_window;
            let mut removed = false;
            for id in delete {
                let fixed = s.graph.find(id).is_none_or(|n| n.node_type == "Master" || n.node_type == "SubgraphOutput");
                if !fixed {
                    s.graph.remove_node(id);
                    if s.preview_node == id {
                        s.preview_node = -1;
                    }
                    removed = true;
                }
            }
            if removed {
                s.select_node(-1);
                self.graph_commit();
            }
        }
        gui::set_cursor_screen_pos(Vec2::new(canvas_at.x + canvas_w + 8.0, canvas_at.y));

        // ---- inspector and previews
        let side = gui::content_region_avail();
        self.toolkit_window(
            "Shader Graph Inspector",
            |f, a| a.build_shader_graph_inspector_ui(f),
            None,
            side.y,
            side.x,
        );
        let s = &mut self.graphs.shader_graph_window;
        let uniform_changed = std::mem::take(&mut s.uniform_edit);
        if std::mem::take(&mut s.value_edit) {
            changed = true;
        }
        if uniform_changed {
            s.dirty = true;
            s.material_version += 1;
        }
        if changed {
            s.dirty = true;
            s.version += 1;
        }
        if changed || uniform_changed || s.pending_commit {
            // Value edits become one undo step when the mouse is released.
            s.pending_commit = true;
            if !gui::is_mouse_down(0) && !gui::want_text_input() {
                s.pending_commit = false;
                self.graph_commit();
            }
        }
    }

    /// The node canvas: drawing and interaction. True when an inline value changed (committed on release).
    fn draw_graph_canvas(&mut self, dl: &mut Canvas, delete: &mut Vec<i32>, open_add: &mut bool) -> bool {
        let e = self.engine.clone();
        let db = e.db().borrow();
        let loader = database_loader(&db);
        let mut changed = false;
        let (c0, csize, m) = (dl.origin(), dl.size(), dl.mouse);
        let c1 = c0 + csize;
        let s = &mut self.graphs.shader_graph_window;
        let infos = node_infos(&s.graph, &db);
        let node_idx: HashMap<i32, usize> = s.graph.nodes.iter().enumerate().map(|(i, n)| (n.id, i)).collect();
        let connected_inputs: HashSet<(i32, i32)> = s.graph.edges.iter().map(|e| (e.to_node, e.to_port)).collect();
        let info = |id: i32| node_idx.get(&id).map(|&i| &infos[i]);
        // Pan: middle drag, or right drag that did not start a link.
        if dl.dragging(2, 6.0) || (dl.dragging(1, 6.0) && s.drag_from_node < 0) {
            s.pan = s.pan + dl.mouse_delta;
            s.panned = true;
        }
        // Zoom: the wheel, about the pointer.
        if dl.hovered && dl.wheel != 0.0 {
            let z = (s.zoom * 1.15f32.powf(dl.wheel)).clamp(MIN_ZOOM, MAX_ZOOM);
            let at = (m - c0 - s.pan) * (1.0 / s.zoom);
            s.pan = m - c0 - at * z;
            s.zoom = z;
        }
        // Frame: F the selection (or everything), A everything.
        let (frame_sel, frame_all) = (dl.focused && dl.key_pressed(Key::F), dl.focused && dl.key_pressed(Key::A));
        if frame_sel || frame_all {
            let ids: Vec<i32> = if frame_sel && !s.selection.is_empty() {
                s.selection.clone()
            } else {
                s.graph.nodes.iter().map(|n| n.id).collect()
            };
            frame_nodes(s, &ids, &infos, csize);
        }
        let z = s.zoom;
        let origin = c0 + s.pan;
        let to_screen = |p: Vec2| origin + p * z;
        let to_graph = |p: Vec2| (p - origin) * (1.0 / z);
        let font = dl.font_size() * z;
        let port_pos = |n: &SGNode, port: i32, output: bool| {
            to_screen(Vec2::new(
                n.x + if output { NODE_WIDTH } else { 0.0 },
                n.y + TITLE_H + port as f32 * ROW_H + ROW_H * 0.5 + 3.0,
            ))
        };
        // Inline default of an unconnected input: the field's span (None when the row has no room).
        let field_of = |n: &SGNode, ni: &NodeInfo, i: usize, dl: &Canvas| -> Option<Field> {
            let p = &ni.ins[i];
            if connected_inputs.contains(&(n.id, i as i32)) || p.dims <= 0 || !p.special.is_empty() {
                return None;
            }
            let pp = port_pos(n, i as i32, false);
            let mut f = Field { dims: if p.dims < 0 { 1 } else { p.dims }, v: p.def, ..Default::default() };
            if let Some(a) = n.params.get(format!("in.{}", p.name)).and_then(Json::as_array) {
                for (c, x) in a.iter().take(4).enumerate() {
                    f.v[c] = x.as_f64().unwrap_or(0.0) as f32;
                }
            }
            // The field fills the row up to the node's edge (or up to the middle when an output shares the row).
            f.x0 = pp.x + 14.0 * z + dl.calc_text_size_sized(&p.name, font).x;
            f.x1 =
                to_screen(Vec2::new(n.x + if i < ni.outs.len() { NODE_WIDTH * 0.5 } else { NODE_WIDTH - 6.0 }, 0.0)).x;
            f.y = pp.y;
            (f.x1 - f.x0 >= 24.0 * z).then_some(f)
        };
        let group_rects: Vec<(i32, Vec2, Vec2, Vec2, Vec2)> = s
            .graph
            .groups
            .iter()
            .filter_map(|g| {
                group_rect_indexed(&s.graph, g, &infos, &node_idx)
                    .map(|(ga, gb)| (g.id, ga, gb, to_screen(ga), to_screen(gb)))
            })
            .collect();
        // The minimap: the nodes and the view, in the lower right corner.
        let mini = s.minimap.then(|| {
            let (b, size) = (c1 - Vec2::new(10.0, 30.0), Vec2::new(MINIMAP_W, MINIMAP_H));
            let (mut lo, mut hi) = (to_graph(c0), to_graph(c1));
            if let Some((a, b)) = nodes_bounds(&s.graph, &infos, None) {
                (lo, hi) = (Vec2::new(lo.x.min(a.x), lo.y.min(a.y)), Vec2::new(hi.x.max(b.x), hi.y.max(b.y)));
            }
            let k = (size.x / (hi.x - lo.x).max(1.0)).min(size.y / (hi.y - lo.y).max(1.0));
            // Centred in the box: graph point p is at at + (p - lo) * k.
            let at = b - size + (size - (hi - lo) * k) * 0.5;
            Minimap { a: b - size, b, at, lo, k }
        });

        // ---- hit testing (the minimap, then the top-most node, then group titles)
        let (mut hit, mut hit_node, mut hit_port, mut hit_comp, mut hit_group) = (Hit::None, -1, -1, -1, -1);
        let reach = (7.0 * z).max(4.0);
        if dl.hovered {
            if mini.as_ref().is_some_and(|mm| m.x >= mm.a.x && m.x < mm.b.x && m.y >= mm.a.y && m.y < mm.b.y) {
                hit = Hit::Minimap;
            }
            for (k, n) in s.graph.nodes.iter().enumerate().rev() {
                if hit != Hit::None {
                    break;
                }
                let ni = &infos[k];
                for i in 0..ni.ins.len() {
                    let pp = port_pos(n, i as i32, false);
                    if (m.x - pp.x).abs() <= reach && (m.y - pp.y).abs() <= reach {
                        (hit, hit_node, hit_port) = (Hit::In, n.id, i as i32);
                        break;
                    }
                    if let Some(f) = field_of(n, ni, i, dl)
                        && m.x >= f.x0
                        && m.x < f.x1
                        && (m.y - f.y).abs() <= 8.0 * z
                    {
                        (hit, hit_node, hit_port) = (Hit::Field, n.id, i as i32);
                        hit_comp = (((m.x - f.x0) / ((f.x1 - f.x0) / f.dims as f32)) as i32).clamp(0, f.dims - 1);
                        break;
                    }
                }
                if hit == Hit::None {
                    for o in 0..ni.outs.len() {
                        let pp = port_pos(n, o as i32, true);
                        if (m.x - pp.x).abs() <= reach && (m.y - pp.y).abs() <= reach {
                            (hit, hit_node, hit_port) = (Hit::Out, n.id, o as i32);
                            break;
                        }
                    }
                }
                if hit != Hit::None {
                    break;
                }
                let (a, b) = (to_screen(Vec2::new(n.x, n.y)), to_screen(Vec2::new(n.x + NODE_WIDTH, n.y + ni.height)));
                if m.x >= a.x && m.x < b.x && m.y >= a.y && m.y < b.y {
                    hit = if m.y < a.y + TITLE_H * z { Hit::Title } else { Hit::Body };
                    hit_node = n.id;
                }
            }
            if hit == Hit::None
                && let Some((id, _, _, _, _)) = group_rects
                    .iter()
                    .rev()
                    .find(|(_, _, _, a, b)| m.x >= a.x && m.x < b.x && m.y >= a.y && m.y < a.y + GROUP_TITLE_H * z)
            {
                (hit, hit_group) = (Hit::Group, *id);
            }
        }

        // ---- drawing
        dl.add_rect_filled(c0, c1, zengine_editor_core::theme::color("canvas"), 0.0);
        let grid = zengine_editor_core::theme::color("canvas-grid");
        let step = 32.0 * z;
        let mut x = s.pan.x.rem_euclid(step);
        while x < csize.x {
            dl.add_line(Vec2::new(c0.x + x, c0.y), Vec2::new(c0.x + x, c1.y), grid, 1.0);
            x += step;
        }
        let mut y = s.pan.y.rem_euclid(step);
        while y < csize.y {
            dl.add_line(Vec2::new(c0.x, c0.y + y), Vec2::new(c1.x, c0.y + y), grid, 1.0);
            y += step;
        }
        // Groups: a frame around their nodes, the title on top.
        for (id, _, _, a, b) in &group_rects {
            let sel = s.selected_group == *id;
            dl.add_rect_filled(*a, *b, gui::rgba(70, 76, 88, 70), 6.0 * z);
            dl.add_rect_filled(*a, Vec2::new(b.x, a.y + GROUP_TITLE_H * z), gui::rgba(70, 76, 88, 130), 6.0 * z);
            let border = if sel { gui::rgba(255, 200, 80, 255) } else { gui::rgba(90, 96, 110, 200) };
            dl.add_rect(*a, *b, border, 6.0 * z, if sel { 2.0 } else { 1.0 });
            if let Some(g) = s.graph.group(*id) {
                dl.push_clip_rect(*a, *b);
                dl.add_text_sized(*a + Vec2::new(10.0, 4.0) * z, gui::rgba(225, 228, 235, 255), &g.title, font * 1.15);
                dl.pop_clip_rect();
            }
        }
        // Links.
        for ed in &s.graph.edges {
            let (Some(&ai), Some(&bi)) = (node_idx.get(&ed.from_node), node_idx.get(&ed.to_node)) else { continue };
            let (a, b) = (&s.graph.nodes[ai], &s.graph.nodes[bi]);
            let (p0, p1) = (port_pos(a, ed.from_port, true), port_pos(b, ed.to_port, false));
            let col = infos[ai]
                .outs
                .get(ed.from_port.max(0) as usize)
                .map_or(gui::rgba(200, 200, 200, 255), |p| port_color(p.dims));
            let dx = (40.0 * z).max((p1.x - p0.x).abs() * 0.5);
            dl.add_bezier_cubic(p0, Vec2::new(p0.x + dx, p0.y), Vec2::new(p1.x - dx, p1.y), p1, col, 2.5 * z.max(0.5));
        }
        // Nodes.
        let text = |dl: &Canvas, p: Vec2, c: gui::Col32, t: &str| dl.add_text_sized(p, c, t, font);
        for (k, n) in s.graph.nodes.iter().enumerate() {
            let ni = &infos[k];
            let a = to_screen(Vec2::new(n.x, n.y));
            let b = to_screen(Vec2::new(n.x + NODE_WIDTH, n.y + ni.height));
            if b.x < c0.x || a.x > c1.x || b.y < c0.y || a.y > c1.y {
                continue;
            }
            let sel = s.selection.contains(&n.id);
            let cc = category_color(&n.node_type);
            let round = 6.0 * z;
            dl.add_rect_filled(a, b, gui::rgba(48, 50, 56, 245), round);
            dl.add_rect_filled(a, Vec2::new(b.x, a.y + TITLE_H * z), cc, round);
            // Square lower corners.
            dl.add_rect_filled(Vec2::new(a.x, a.y + (TITLE_H - 6.0) * z), Vec2::new(b.x, a.y + TITLE_H * z), cc, 0.0);
            let border = if sel { gui::rgba(255, 200, 80, 255) } else { gui::rgba(20, 20, 24, 255) };
            dl.add_rect(a, b, border, round, if sel { 2.0 } else { 1.0 });
            text(dl, a + Vec2::new(8.0, 4.0) * z, gui::rgba(240, 240, 245, 255), &ni.title);
            if s.preview_node == n.id {
                text(dl, Vec2::new(b.x - 18.0 * z, a.y + 4.0 * z), gui::rgba(255, 220, 120, 255), "P");
            }
            // Inputs (with inline defaults when not connected).
            for (i, p) in ni.ins.iter().enumerate() {
                let pp = port_pos(n, i as i32, false);
                let connected = connected_inputs.contains(&(n.id, i as i32));
                let pc = port_color(p.dims);
                if connected {
                    dl.add_circle_filled(pp, 5.0 * z, pc);
                } else {
                    dl.add_circle(pp, 5.0 * z, pc, 1.5);
                }
                if hit == Hit::In && hit_node == n.id && hit_port == i as i32 {
                    dl.add_circle(pp, 7.5 * z, gui::rgba(255, 255, 255, 160), 1.0);
                }
                text(dl, Vec2::new(pp.x + 9.0 * z, pp.y - font * 0.55), gui::rgba(210, 210, 215, 255), &p.name);
                let Some(f) = field_of(n, ni, i, dl) else { continue };
                let cw = (f.x1 - f.x0) / f.dims as f32;
                for c in 0..f.dims {
                    let fa = Vec2::new(f.x0 + c as f32 * cw, f.y - 8.0 * z);
                    let fb = Vec2::new(f.x0 + (c + 1) as f32 * cw - 2.0 * z, f.y + 8.0 * z);
                    let active = s.field_node == n.id && s.field_port == i as i32 && s.field_comp == c;
                    let over = hit == Hit::Field && hit_node == n.id && hit_port == i as i32 && hit_comp == c;
                    let bg = if active {
                        gui::rgba(58, 74, 105, 255)
                    } else if over {
                        gui::rgba(44, 46, 54, 255)
                    } else {
                        gui::rgba(32, 33, 38, 255)
                    };
                    dl.add_rect_filled(fa, fb, bg, 3.0 * z);
                    let v = f.v[c as usize];
                    let txt = if f.dims == 1 { format!("{v:.2}") } else { format!("{v:.1}") };
                    let ts = dl.calc_text_size_sized(&txt, font);
                    dl.push_clip_rect(fa, fb);
                    text(
                        dl,
                        Vec2::new((fa.x + fb.x - ts.x) * 0.5, f.y - ts.y * 0.5),
                        gui::rgba(200, 202, 210, 255),
                        &txt,
                    );
                    dl.pop_clip_rect();
                }
            }
            // Outputs.
            for (o, p) in ni.outs.iter().enumerate() {
                let pp = port_pos(n, o as i32, true);
                dl.add_circle_filled(pp, 5.0 * z, port_color(p.dims));
                if hit == Hit::Out && hit_node == n.id && hit_port == o as i32 {
                    dl.add_circle(pp, 7.5 * z, gui::rgba(255, 255, 255, 160), 1.0);
                }
                let ts = dl.calc_text_size_sized(&p.name, font);
                text(dl, Vec2::new(pp.x - 9.0 * z - ts.x, pp.y - font * 0.55), gui::rgba(210, 210, 215, 255), &p.name);
            }
        }
        // Link being dragged.
        if s.drag_from_node >= 0
            && let Some(a) = s.graph.find(s.drag_from_node)
        {
            let (p0, p1) = (port_pos(a, s.drag_from_port, true), m);
            let dx = (40.0 * z).max((p1.x - p0.x).abs() * 0.5);
            dl.add_bezier_cubic(
                p0,
                Vec2::new(p0.x + dx, p0.y),
                Vec2::new(p1.x - dx, p1.y),
                p1,
                gui::rgba(255, 255, 255, 200),
                2.0,
            );
        }
        // Selection rectangle.
        if let Some(start) = s.band {
            let a = to_screen(start);
            let (lo, hi) = (Vec2::new(a.x.min(m.x), a.y.min(m.y)), Vec2::new(a.x.max(m.x), a.y.max(m.y)));
            dl.add_rect_filled(lo, hi, gui::rgba(90, 160, 255, 40), 0.0);
            dl.add_rect(lo, hi, gui::rgba(90, 160, 255, 200), 0.0, 1.0);
        }
        if let Some(mm) = &mini {
            dl.add_rect_filled(mm.a, mm.b, gui::rgba(18, 19, 22, 225), 4.0);
            dl.push_clip_rect(mm.a, mm.b);
            for (_, ga, gb, _, _) in &group_rects {
                dl.add_rect(mm.at_graph(*ga), mm.at_graph(*gb), gui::rgba(110, 118, 135, 200), 2.0, 1.0);
            }
            for (k, n) in s.graph.nodes.iter().enumerate() {
                let (a, b) = (Vec2::new(n.x, n.y), Vec2::new(n.x + NODE_WIDTH, n.y + infos[k].height));
                let c = if s.selection.contains(&n.id) {
                    gui::rgba(255, 200, 80, 255)
                } else {
                    category_color(&n.node_type)
                };
                dl.add_rect_filled(mm.at_graph(a), mm.at_graph(b), c, 1.0);
            }
            dl.add_rect(mm.at_graph(to_graph(c0)), mm.at_graph(to_graph(c1)), gui::rgba(235, 235, 240, 220), 0.0, 1.0);
            dl.pop_clip_rect();
            dl.add_rect(mm.a, mm.b, gui::rgba(70, 72, 80, 255), 4.0, 1.0);
        }
        if dl.drag_over().get("type").and_then(Json::as_str) == Some("sgProperty") {
            dl.add_rect(c0, c1, gui::rgba(90, 160, 255, 200), 0.0, 2.0);
        }
        dl.add_text(
            Vec2::new(c0.x + 8.0, c1.y - 20.0),
            gui::rgba(120, 120, 130, 255),
            "Right-click: add node   Drag output -> input: connect   Drag on empty space: select   Ctrl+G: group   \
             Wheel: zoom   Middle/right drag: pan   F / A: frame selection / all   Del: delete",
        );
        if hit == Hit::Field || s.field_node >= 0 {
            dl.set_cursor(Cursor::ResizeHorizontal);
        }
        if (hit == Hit::In || hit == Hit::Out)
            && let Some(ni) = info(hit_node)
        {
            let ports = if hit == Hit::In { &ni.ins } else { &ni.outs };
            if let Some(p) = ports.get(hit_port as usize) {
                let t = match p.dims {
                    d if d <= 0 => "any",
                    1 => "float",
                    2 => "float2",
                    3 => "float3",
                    _ => "float4",
                };
                dl.set_tooltip(&format!("{} ({t})", p.name));
            }
        }

        // ---- interaction
        let mut commit = false;
        let additive = dl.ctrl || dl.shift;
        if dl.clicked(0) {
            match hit {
                Hit::Out => {
                    s.drag_from_node = hit_node;
                    s.drag_from_port = hit_port;
                }
                Hit::In => {
                    if let Some(ed) = s.graph.input_edge(hit_node, hit_port).copied() {
                        // Pick an existing link up from its input end.
                        s.drag_from_node = ed.from_node;
                        s.drag_from_port = ed.from_port;
                        s.graph.edges.retain(|x| !(x.to_node == hit_node && x.to_port == hit_port));
                        commit = true;
                    }
                }
                Hit::Field => {
                    s.select_node(hit_node);
                    s.field_node = hit_node;
                    s.field_port = hit_port;
                    s.field_comp = hit_comp;
                    s.field_start_x = m.x;
                    s.field_start_v = 0.0;
                    if let (Some(n), Some(ni)) = (s.graph.find(hit_node), info(hit_node))
                        && let Some(f) = field_of(n, ni, hit_port as usize, dl)
                    {
                        s.field_start_v = f.v[hit_comp as usize];
                    }
                }
                Hit::Title | Hit::Body => {
                    if additive {
                        // Ctrl / Shift: in or out of the selection.
                        if let Some(i) = s.selection.iter().position(|&x| x == hit_node) {
                            s.selection.remove(i);
                            s.selected = s.selection.last().copied().unwrap_or(-1);
                        } else {
                            s.selection.push(hit_node);
                            s.selected = hit_node;
                        }
                    } else if s.selection.contains(&hit_node) {
                        s.selected = hit_node; // keeps the selection to move it together
                    } else {
                        s.select_node(hit_node);
                    }
                    s.selected_group = -1;
                    s.drag_node = hit_node;
                }
                Hit::Group => {
                    s.select_node(-1);
                    s.selected_group = hit_group;
                    s.drag_group = hit_group;
                }
                Hit::Minimap => s.minimap_drag = true,
                Hit::None => {
                    if !additive {
                        s.select_node(-1);
                    }
                    s.selected_group = -1;
                    s.band = Some(to_graph(m));
                }
            }
        }
        // The minimap moves the view to the point under the pointer.
        if s.minimap_drag {
            if !dl.down(0) {
                s.minimap_drag = false;
            } else if let Some(mm) = &mini {
                let p = mm.lo + (m - mm.at) * (1.0 / mm.k);
                s.pan = csize * 0.5 - p * z;
            }
        }
        // Selecting by area: the nodes the rectangle touches.
        if let Some(start) = s.band
            && !dl.down(0)
        {
            let end = to_graph(m);
            let (lo, hi) =
                (Vec2::new(start.x.min(end.x), start.y.min(end.y)), Vec2::new(start.x.max(end.x), start.y.max(end.y)));
            if hi.x - lo.x > 2.0 / z || hi.y - lo.y > 2.0 / z {
                for (k, n) in s.graph.nodes.iter().enumerate() {
                    let inside = n.x < hi.x && n.x + NODE_WIDTH > lo.x && n.y < hi.y && n.y + infos[k].height > lo.y;
                    if inside && !s.selection.contains(&n.id) {
                        s.selection.push(n.id);
                    }
                }
                s.selected = s.selection.last().copied().unwrap_or(-1);
            }
            s.band = None;
        }
        // Moving a node by its title or body (with the rest of the selection), or a group by its title.
        let moving: Vec<i32> = if s.drag_node >= 0 {
            if s.selection.contains(&s.drag_node) { s.selection.clone() } else { vec![s.drag_node] }
        } else if s.drag_group >= 0 {
            s.graph.group(s.drag_group).map(|g| g.nodes.clone()).unwrap_or_default()
        } else {
            Vec::new()
        };
        if s.drag_node >= 0 || s.drag_group >= 0 {
            if !dl.down(0) {
                (s.drag_node, s.drag_group) = (-1, -1);
                if s.moved {
                    s.moved = false;
                    commit = true;
                }
            } else if dl.dragging(0, 2.0) && (dl.mouse_delta.x != 0.0 || dl.mouse_delta.y != 0.0) {
                let d = dl.mouse_delta * (1.0 / z);
                for id in &moving {
                    if let Some(n) = s.graph.find_mut(*id) {
                        n.x += d.x;
                        n.y += d.y;
                        s.moved = true;
                    }
                }
            }
        }
        // Dragging an inline field changes it (Shift: x10, Ctrl: x0.1).
        if s.field_node >= 0 {
            let fnode = s.graph.find(s.field_node).cloned();
            match fnode {
                Some(n) if dl.down(0) => {
                    if dl.dragging(0, 2.0)
                        && let Some(ni) = info(n.id)
                        && (s.field_port as usize) < ni.ins.len()
                        && let Some(mut f) = field_of(&n, ni, s.field_port as usize, dl)
                    {
                        let speed = 0.01 * if dl.shift { 10.0 } else { 1.0 } * if dl.ctrl { 0.1 } else { 1.0 };
                        f.v[s.field_comp as usize] = s.field_start_v + (m.x - s.field_start_x) * speed;
                        let arr: Vec<Json> = f.v.iter().take(f.dims as usize).map(|v| f32_json(*v)).collect();
                        let key = format!("in.{}", ni.ins[s.field_port as usize].name);
                        if let Some(nm) = s.graph.find_mut(n.id) {
                            nm.params[key.as_str()] = Json::Array(arr);
                        }
                        changed = true;
                    }
                }
                _ => s.field_node = -1,
            }
        }
        // Right button: on a node or a group its menu, on empty space (without panning) the add-node menu.
        if dl.clicked(1) {
            s.right_pending = hit_node < 0 && hit_group < 0;
            if hit_node >= 0 {
                if !s.selection.contains(&hit_node) {
                    s.select_node(hit_node);
                }
                s.selected = hit_node;
                s.ctx_node = hit_node;
                menu::open_popup("##nodectx");
            } else if hit_group >= 0 {
                s.select_node(-1);
                s.selected_group = hit_group;
                s.ctx_group = hit_group;
                menu::open_popup("##groupctx");
            }
        }
        if dl.released(1) {
            if s.right_pending && !s.panned {
                s.add_at = to_graph(m);
                *open_add = true;
            }
            s.right_pending = false;
            s.panned = false;
        }
        if dl.released(2) {
            s.panned = false;
        }
        // Link dropped: on an input connects, on empty space offers a node connected to this output.
        let mut status = None;
        if s.drag_from_node >= 0 && !dl.down(0) {
            if hit == Hit::In {
                if s.graph.connect(s.drag_from_node, s.drag_from_port, hit_node, hit_port, &loader) {
                    commit = true;
                } else {
                    status = Some("Cannot connect these ports (type mismatch or cycle)");
                }
            } else if hit != Hit::Out {
                s.add_at = to_graph(m);
                s.connect_from_node = s.drag_from_node;
                s.connect_from_port = s.drag_from_port;
                *open_add = true;
            }
            s.drag_from_node = -1;
        }
        let mut group_selection = dl.focused && dl.ctrl && dl.key_pressed(Key::G);
        if menu::begin_popup("##nodectx") {
            let ctx = s.ctx_node;
            if let Some(n) = s.graph.find(ctx).cloned() {
                let fixed = n.node_type == "Master" || n.node_type == "SubgraphOutput";
                let has_outs = info(ctx).is_some_and(|i| !i.outs.is_empty());
                if has_outs && menu::menu_item("Preview this node", None, false, true) {
                    s.preview_node = n.id;
                    s.preview_port = 0;
                }
                if menu::menu_item("Group Selection", Some("Ctrl+G"), false, true) {
                    group_selection = true;
                }
                if s.graph.group_of(ctx).is_some() && menu::menu_item("Remove from Group", None, false, true) {
                    s.graph.ungroup_nodes(&[ctx]);
                    commit = true;
                }
                if !fixed && menu::menu_item("Delete", Some("Del"), false, true) {
                    delete.extend(s.selection.iter().copied());
                }
                if !fixed && menu::menu_item("Duplicate", None, false, true) {
                    let id = s.graph.add_node(&n.node_type, n.x + 30.0, n.y + 30.0);
                    if let Some(nn) = s.graph.find_mut(id) {
                        nn.params = n.params.clone();
                    }
                    s.select_node(id);
                    commit = true;
                }
            }
            menu::end_popup();
        }
        if menu::begin_popup("##groupctx") {
            if s.graph.group(s.ctx_group).is_some() && menu::menu_item("Ungroup", Some("Del"), false, true) {
                let nodes = s.graph.group(s.ctx_group).map(|g| g.nodes.clone()).unwrap_or_default();
                s.graph.ungroup_nodes(&nodes);
                s.selected_group = -1;
                commit = true;
            }
            menu::end_popup();
        }
        if group_selection && !s.selection.is_empty() {
            s.selected_group = s.graph.add_group("Group", &s.selection);
            commit = true;
        }
        if dl.focused && dl.key_pressed(Key::Delete) {
            if !s.selection.is_empty() {
                delete.extend(s.selection.iter().copied());
            } else if let Some(g) = s.graph.group(s.selected_group).cloned() {
                // A group goes, its nodes stay.
                s.graph.ungroup_nodes(&g.nodes);
                s.selected_group = -1;
                commit = true;
            }
        }
        // Properties dragged from the blackboard become Property nodes.
        let drop = dl.dropped().clone();
        if drop.get("type").and_then(Json::as_str) == Some("sgProperty") {
            let at = to_graph(m);
            let id = s.graph.add_node("Property", at.x, at.y);
            if let Some(n) = s.graph.find_mut(id) {
                n.params["property"] = json!(drop.get("name").and_then(Json::as_str).unwrap_or(""));
            }
            commit = true;
        }
        std::mem::drop(loader);
        std::mem::drop(db);
        if let Some(st) = status {
            self.set_status(st, 0);
        }
        if commit {
            self.graph_commit();
        }
        changed
    }

    fn shader_graph_test_command(&mut self, c: &str) -> bool {
        if let Some(k) = c.strip_prefix("create-graph:") {
            let folder = self.current_folder.clone();
            self.selected_asset =
                self.create_shader_graph_asset(&folder, k == "sub", if k == "unlit" { "Unlit" } else { "Lit" });
            return true;
        }
        if c == "graph-save" {
            self.save_shader_graph();
            return true;
        }
        let open = self.graphs.shader_graph_window.open;
        if let Some(a) = c.strip_prefix("graph-add:")
            && open
        {
            // graph-add:<type>|x y (selects the new node)
            let (ty, rest) = a.split_once('|').unwrap_or((a, ""));
            let v: Vec<f32> = rest.split_whitespace().map_while(|x| x.parse().ok()).collect();
            let (x, y) = (v.first().copied().unwrap_or(0.0), v.get(1).copied().unwrap_or(0.0));
            let id = self.graphs.shader_graph_window.graph.add_node(ty, x, y);
            self.graphs.shader_graph_window.select_node(id);
            self.graph_commit();
            return true;
        }
        let ids = |a: &str| -> Vec<i32> { a.split_whitespace().map_while(|x| x.parse().ok()).collect() };
        if let Some(a) = c.strip_prefix("graph-select:")
            && open
        {
            let s = &mut self.graphs.shader_graph_window;
            s.selection = ids(a);
            s.selected = s.selection.last().copied().unwrap_or(-1);
            s.selected_group = -1;
            return true;
        }
        if let Some(a) = c.strip_prefix("graph-group:")
            && open
        {
            let s = &mut self.graphs.shader_graph_window;
            s.selected_group = s.graph.add_group("Group", &ids(a));
            s.select_node(-1);
            self.graph_commit();
            return true;
        }
        if let Some(a) = c.strip_prefix("graph-zoom:")
            && open
        {
            self.graphs.shader_graph_window.zoom = a.trim().parse::<f32>().unwrap_or(1.0).clamp(MIN_ZOOM, MAX_ZOOM);
            return true;
        }
        if c == "graph-frame" && open {
            let e = self.engine.clone();
            let infos = node_infos(&self.graphs.shader_graph_window.graph, &e.db().borrow());
            let s = &mut self.graphs.shader_graph_window;
            let all: Vec<i32> = s.graph.nodes.iter().map(|n| n.id).collect();
            let size = s.canvas.size();
            frame_nodes(s, &all, &infos, size);
            return true;
        }
        if let Some(a) = c.strip_prefix("graph-connect:")
            && open
        {
            let v: Vec<i32> = a.split_whitespace().map_while(|x| x.parse().ok()).collect();
            if v.len() == 4 {
                let e = self.engine.clone();
                let ok = {
                    let db = e.db().borrow();
                    let loader = database_loader(&db);
                    self.graphs.shader_graph_window.graph.connect(v[0], v[1], v[2], v[3], &loader)
                };
                if ok {
                    self.graph_commit();
                }
            }
            return true;
        }
        if let Some(a) = c.strip_prefix("graph-preview:")
            && open
        {
            self.graphs.shader_graph_window.preview_node = a.trim().parse().unwrap_or(0);
            return true;
        }
        false
    }

    fn build_shader_graph_toolbar_ui(&mut self, f: &mut Form<EditorApp>) {
        use_graph_styles(f);
        f.begin_box("sg-bar");
        f.dyn_text(
            |a| {
                format!(
                    "{}{}",
                    a.graphs.shader_graph_window.path,
                    if a.graphs.shader_graph_window.dirty { " *" } else { "" }
                )
            },
            "sg-path",
        );
        f.btn("Save", |a| a.save_shader_graph(), "");
        let undo = f.btn("Undo", |a| a.graphs.shader_graph_window.want_undo = true, "");
        f.enable_if(undo, |a| !a.graphs.shader_graph_window.undo.is_empty());
        let redo = f.btn("Redo", |a| a.graphs.shader_graph_window.want_redo = true, "");
        f.enable_if(redo, |a| !a.graphs.shader_graph_window.redo.is_empty());
        f.bool_at("", |a| &mut a.graphs.shader_graph_window.show_code).set_text("Generated Code");
        f.bool_at("", |a| &mut a.graphs.shader_graph_window.minimap).set_text("Minimap");
        f.dyn_text(|a| format!("{:.0}%", a.graphs.shader_graph_window.zoom * 100.0), "sg-path");
        f.end();
    }

    fn build_shader_graph_blackboard_ui(&mut self, f: &mut Form<EditorApp>) {
        use_graph_styles(f);
        f.begin_scroll("sg-panel");
        f.rebuilding(
            |a| {
                let g = &a.graphs.shader_graph_window.graph;
                let mut k = format!("{}|{}|", g.subgraph as i32, g.properties.len());
                k.extend(g.properties.iter().map(|p| format!("{}{},", p.name, prop_type_index(p.prop_type))));
                k += "|";
                k.extend(g.keywords.iter().map(|kw| format!("{},", kw.name)));
                k
            },
            |b, app| app.build_blackboard_block(b),
            "",
        );
        f.end();
    }

    fn build_blackboard_block(&mut self, b: &mut Form<EditorApp>) {
        let g = self.graphs.shader_graph_window.graph.clone();
        if !g.subgraph {
            b.text("Graph", "sg-title");
            b.choice(
                "Target",
                |_| vec!["Lit".into(), "Unlit".into()],
                |a| (a.graphs.shader_graph_window.graph.target == "Unlit") as i32,
                |a, i| {
                    a.graphs.shader_graph_window.graph.target = if i == 1 { "Unlit" } else { "Lit" }.into();
                    a.graph_commit();
                },
            );
            b.choice_at_with(
                "Cull",
                vec!["Off".into(), "Front".into(), "Back".into()],
                |a| &mut a.graphs.shader_graph_window.graph.cull,
                |a| a.graph_commit(),
            );
            b.bool_at_with(
                "Transparent",
                |a| &mut a.graphs.shader_graph_window.graph.transparent,
                |a| a.graph_commit(),
            );
            b.bool_at_with("Alpha Clip", |a| &mut a.graphs.shader_graph_window.graph.alpha_clip, |a| a.graph_commit());
            b.note("Pipeline: built-in forward");
        }
        b.text(if g.subgraph { "Inputs" } else { "Properties" }, "sg-title");
        let n_types = if g.subgraph { 5 } else { 6 };
        for (i, p) in g.properties.iter().enumerate() {
            let fold = b.begin_section(&format!("{}  ({})", p.name, SG_TYPES[prop_type_index(p.prop_type)]), false);
            fold.toggle().el().set_user_value("sgProperty", p.name.clone());
            fold.toggle().set_tooltip("Drag onto the canvas to create a Property node");
            b.text_in(
                "Name",
                move |a| prop(a, i).map(|p| p.name.clone()).unwrap_or_default(),
                move |a, v| {
                    if v.is_empty() {
                        return;
                    }
                    let Some(old) = prop(a, i).map(|p| p.name.clone()) else { return };
                    for n in &mut a.graphs.shader_graph_window.graph.nodes {
                        if n.node_type == "Property" && pstr(n, "property", "") == old {
                            n.params["property"] = json!(v);
                        }
                    }
                    if let Some(p) = prop(a, i) {
                        p.name = v;
                    }
                    a.graph_commit();
                },
                false,
            );
            b.text_in(
                "Display",
                move |a| prop(a, i).map(|p| p.display.clone()).unwrap_or_default(),
                move |a, v| {
                    if let Some(p) = prop(a, i) {
                        p.display = v;
                    }
                    edit(a);
                },
                false,
            );
            b.choice(
                "Type",
                move |_| SG_TYPES[..n_types].iter().map(|s| s.to_string()).collect(),
                move |a| prop(a, i).map_or(0, |p| prop_type_index(p.prop_type) as i32),
                move |a, t| {
                    if let (Some(p), Some(pt)) = (prop(a, i), PROP_TYPES.get(t.max(0) as usize)) {
                        p.prop_type = *pt;
                    }
                    a.graph_commit();
                },
            );
            let value = move |a: &mut EditorApp| prop(a, i).map_or([0.0; 4], |p| p.value);
            let set_value = move |a: &mut EditorApp, v: [f32; 4]| {
                if let Some(p) = prop(a, i) {
                    p.value = v;
                }
                a.graphs.shader_graph_window.uniform_edit = true;
            };
            match p.prop_type {
                PropertyType::Color => {
                    json_color_field(b, "Default", value, set_value, true);
                }
                PropertyType::Vector => {
                    json_vector_field(b, "Default", 4, value, set_value);
                }
                PropertyType::Range => {
                    json_vector_field(
                        b,
                        "Min / Max",
                        2,
                        move |a| prop(a, i).map_or([0.0; 4], |p| [p.min, p.max, 0.0, 0.0]),
                        move |a, v| {
                            if let Some(p) = prop(a, i) {
                                p.min = v[0];
                                p.max = v[1];
                            }
                            edit(a);
                        },
                    );
                    b.number(
                        "Default",
                        false,
                        move |a| value(a)[0] as f64,
                        move |a, x| {
                            let mut v = value(a);
                            v[0] = x as f32;
                            set_value(a, v);
                        },
                    );
                }
                PropertyType::Texture | PropertyType::Texture3D => {
                    const DEFS: [&str; 4] = ["white", "black", "gray", "bump"];
                    b.choice(
                        "Default",
                        |_| DEFS.map(String::from).to_vec(),
                        move |a| {
                            prop(a, i).map_or(0, |p| DEFS.iter().position(|d| *d == p.texture).unwrap_or(0) as i32)
                        },
                        move |a, d| {
                            if let (Some(p), Some(t)) = (prop(a, i), DEFS.get(d.max(0) as usize)) {
                                p.texture = t.to_string();
                            }
                            a.graph_commit();
                        },
                    );
                }
                _ => {
                    b.number(
                        "Default",
                        false,
                        move |a| value(a)[0] as f64,
                        move |a, x| {
                            let mut v = value(a);
                            v[0] = x as f32;
                            set_value(a, v);
                        },
                    );
                }
            }
            b.btn(
                "Remove",
                move |a| {
                    if a.graphs.shader_graph_window.graph.properties.try_remove(i).is_some() {
                        a.graph_commit();
                    }
                },
                "ed-mini",
            );
            b.end();
        }
        let add = b.btn_plain("+ Property", "");
        let q = b.queue();
        let subgraph = g.subgraph;
        add.set_clicked(move || {
            let Some(panel) = add.el().panel() else { return };
            let wb = add.el().world_bound();
            let items: Vec<MenuItem> = (0..if subgraph { 5 } else { 6 })
                .map(|t| {
                    let q = q.clone();
                    MenuItem::new(SG_TYPES[t], move || {
                        q.push(move |a: &mut EditorApp| {
                            let gg = &mut a.graphs.shader_graph_window.graph;
                            let base = if gg.subgraph { "In".to_string() } else { format!("_{}", SG_TYPES[t]) };
                            let mut name = base.clone();
                            let mut k = 1;
                            while gg.properties.iter().any(|q| q.name == name) {
                                name = format!("{base}{k}");
                                k += 1;
                            }
                            let mut p = SGProperty {
                                display: name.clone(),
                                name,
                                prop_type: PROP_TYPES[t],
                                ..Default::default()
                            };
                            if p.prop_type == PropertyType::Color {
                                p.value = [1.0; 4];
                            }
                            gg.properties.push(p);
                            a.graph_commit();
                        })
                    })
                })
                .collect();
            zengine_ui::uitk::show_menu(&panel, Vec2::new(wb.x, wb.bottom()), items, 0.0);
        });
        b.text("Keywords", "sg-title");
        for (i, kw) in g.keywords.iter().enumerate() {
            let (n1, n2) = (kw.name.clone(), kw.name.clone());
            b.begin_row("sg-row");
            let on = b.bool(
                "",
                move |a| a.graphs.shader_graph_window.preview_keywords.contains(&n1),
                move |a, v| {
                    let pk = &mut a.graphs.shader_graph_window.preview_keywords;
                    if v {
                        pk.push(n2.clone());
                    } else {
                        pk.retain(|k| *k != n2);
                    }
                    a.graphs.shader_graph_window.version += 1;
                },
            );
            on.set_tooltip("Enabled in the preview");
            b.text(&kw.name, "ed-cell ed-cell--grow");
            b.btn(
                "x",
                move |a| {
                    if a.graphs.shader_graph_window.graph.keywords.try_remove(i).is_some() {
                        a.graph_commit();
                    }
                },
                "ed-mini",
            );
            b.end();
        }
        let kw = b.text_in(
            "",
            |_| String::new(),
            |a, v| {
                let v = v.to_uppercase();
                if v.is_empty() {
                    return;
                }
                a.graphs.shader_graph_window.graph.keywords.push(SGKeyword { name: v, shader_feature: false });
                a.graph_commit();
            },
            true,
        );
        kw.input().set_placeholder("NEW_KEYWORD");
    }

    fn build_shader_graph_inspector_ui(&mut self, f: &mut Form<EditorApp>) {
        use_graph_styles(f);
        f.begin_scroll("sg-panel");
        f.rebuilding(
            |a| {
                let e = a.engine.clone();
                let db = e.db().borrow();
                let s = &a.graphs.shader_graph_window;
                let g = &s.graph;
                let mut k = format!("{}|{}|{}|", s.selected, s.preview_node, s.selected_group);
                if let Some(n) = g.find(s.selected) {
                    let outs = g.outputs(n, &database_loader(&db)).len();
                    k += &format!("{}|{}|{}", n.node_type, pstr(n, "mode", ""), outs);
                    for key in ["inputs", "outputs"] {
                        if let Some(l) = n.params.get(key).and_then(Json::as_array) {
                            k += &l.len().to_string();
                        }
                    }
                }
                k.extend(g.properties.iter().map(|p| format!("|{}", p.name)));
                k.extend(g.keywords.iter().map(|kw| format!("#{}", kw.name)));
                k
            },
            |b, app| app.build_graph_inspector_block(b),
            "",
        );
        // Previews (render targets) and errors.
        f.imgui(|a| a.draw_shader_graph_previews());
        f.rebuilding(
            |a| {
                let mut k: String = a.graphs.shader_graph_window.errors.iter().map(|e| format!("{e}\n")).collect();
                k += &a.graph_render_error();
                k
            },
            |b, app| {
                let rerr = app.graph_render_error();
                let errors = app.graphs.shader_graph_window.errors.clone();
                if errors.is_empty() && rerr.is_empty() {
                    return;
                }
                b.text("Errors", "sg-title");
                for e in &errors {
                    b.text(e, "sg-error");
                }
                if !rerr.is_empty() {
                    b.text(&rerr, "sg-error");
                }
            },
            "",
        );
        f.end();
    }

    /// The renderer's compile error of the main preview.
    fn graph_render_error(&self) -> String {
        let p = format!("{}#main", self.graphs.shader_graph_window.path);
        self.renderer.as_ref().map(|r| r.shader_error(&p).to_string()).unwrap_or_default()
    }

    fn build_graph_inspector_block(&mut self, b: &mut Form<EditorApp>) {
        let e = self.engine.clone();
        let g = self.graphs.shader_graph_window.graph.clone();
        let Some(n) = g.find(self.graphs.shader_graph_window.selected).cloned() else {
            let gid = self.graphs.shader_graph_window.selected_group;
            if let Some(group) = g.group(gid) {
                b.text("Group", "sg-title");
                b.note(&format!("{} node(s)", group.nodes.len()));
                b.text_in(
                    "Title",
                    move |a| a.graphs.shader_graph_window.graph.group(gid).map(|g| g.title.clone()).unwrap_or_default(),
                    move |a, v| {
                        if let Some(g) = a.graphs.shader_graph_window.graph.group_mut(gid) {
                            g.title = v;
                        }
                        a.graph_commit();
                    },
                    true,
                );
                b.btn(
                    "Ungroup",
                    move |a| {
                        let s = &mut a.graphs.shader_graph_window;
                        let nodes = s.graph.group(gid).map(|g| g.nodes.clone()).unwrap_or_default();
                        s.graph.ungroup_nodes(&nodes);
                        s.selected_group = -1;
                        a.graph_commit();
                    },
                    "",
                );
                return;
            }
            b.note("Select a node to edit it.");
            return;
        };
        let (ins, outs, title) = {
            let db = e.db().borrow();
            let loader = database_loader(&db);
            (g.inputs(&n, &loader), g.outputs(&n, &loader), node_title(&g, &n, &db))
        };
        let id = n.id;
        let commit = |a: &mut EditorApp| a.graph_commit();
        b.text(&title, "sg-title");
        b.note(&format!("{} (node {id})", n.node_type));
        let ty = n.node_type.as_str();
        let vec = |b: &mut Form<EditorApp>, label: &str, dims: usize, d0: f32| {
            let read = move |a: &mut EditorApp| {
                json_floats(node(a, id).and_then(|n| n.params.get("value")), [d0, d0, d0, 1.0])
            };
            let write = move |a: &mut EditorApp, v: [f32; 4]| {
                if let Some(n) = node(a, id) {
                    n.params["value"] = Json::Array(v.iter().map(|x| f32_json(*x)).collect());
                }
                edit(a);
            };
            if dims == 4 && ty == "Color" {
                json_color_field(b, label, read, write, true);
            } else {
                json_vector_field(b, label, dims, read, write);
            }
        };
        match ty {
            "Float" => {
                b.number(
                    "Value",
                    false,
                    move |a| node(a, id).and_then(|n| n.params.get("value")?.as_f64()).unwrap_or(0.0),
                    move |a, v| {
                        if let Some(n) = node(a, id) {
                            n.params["value"] = f32_json(v as f32);
                        }
                        edit(a);
                    },
                );
            }
            "Vector 2" => vec(b, "Value", 2, 0.0),
            "Vector 3" => vec(b, "Value", 3, 0.0),
            "Vector 4" => vec(b, "Value", 4, 0.0),
            "Color" => vec(b, "Value", 4, 1.0),
            "Position" | "Normal" => {
                b.choice_static(
                    "Space",
                    vec!["World".into(), "Object".into()],
                    move |a| node(a, id).is_some_and(|n| pstr(n, "space", "World") == "Object") as i32,
                    move |a, s| {
                        if let Some(n) = node(a, id) {
                            n.params["space"] = json!(if s != 0 { "Object" } else { "World" });
                        }
                        commit(a);
                    },
                );
            }
            "Swizzle" => {
                b.text_in(
                    "Mask",
                    move |a| node(a, id).map(|n| pstr(n, "mask", "xyz")).unwrap_or_default(),
                    move |a, v| {
                        if let Some(n) = node(a, id) {
                            n.params["mask"] = json!(v);
                        }
                        commit(a);
                    },
                    false,
                );
            }
            "Property" | "Keyword" => {
                let is_prop = ty == "Property";
                let names = move |a: &EditorApp| -> Vec<String> {
                    let g = &a.graphs.shader_graph_window.graph;
                    if is_prop {
                        g.properties.iter().map(|p| p.name.clone()).collect()
                    } else {
                        g.keywords.iter().map(|k| k.name.clone()).collect()
                    }
                };
                let key = if is_prop { "property" } else { "keyword" };
                b.choice(
                    if is_prop { "Property" } else { "Keyword" },
                    move |a| names(a),
                    move |a| {
                        let cur = node(a, id).map(|n| pstr(n, key, "")).unwrap_or_default();
                        names(a).iter().position(|x| *x == cur).map_or(-1, |i| i as i32)
                    },
                    move |a, i| {
                        let n = names(a);
                        if let Some(v) = n.get(i.max(0) as usize).filter(|_| i >= 0).cloned()
                            && let Some(nd) = node(a, id)
                        {
                            nd.params[key] = json!(v);
                            commit(a);
                        }
                    },
                );
                if !is_prop && g.keywords.is_empty() {
                    b.note("Add keywords on the left first.");
                }
            }
            "SubGraph" => {
                type SubCache = (u64, String, Vec<(String, String)>);
                let cache: std::rc::Rc<RefCell<SubCache>> =
                    std::rc::Rc::new(RefCell::new((u64::MAX, String::new(), Vec::new())));
                let refresh = move |a: &EditorApp, cache: &RefCell<SubCache>| {
                    let db = a.db();
                    let ver = db.version();
                    let own = a.graphs.shader_graph_window.path.as_str();
                    let mut c = cache.borrow_mut();
                    if c.0 == ver && c.1 == own {
                        return;
                    }
                    c.0 = ver;
                    c.1.clear();
                    c.1.push_str(own);
                    c.2 = db
                        .all()
                        .iter()
                        .filter(|r| r.path.ends_with(".shadersubgraph") && r.path.len() > 15 && r.path != own)
                        .map(|r| (r.path.clone(), r.guid.to_string()))
                        .collect();
                };
                let (c1, c2, c3) = (cache.clone(), cache.clone(), cache);
                b.choice(
                    "Asset",
                    move |a| {
                        refresh(a, &c1);
                        c1.borrow().2.iter().map(|s| s.0.clone()).collect()
                    },
                    move |a| {
                        refresh(a, &c2);
                        let cur = node(a, id).map(|n| pstr(n, "asset", "")).unwrap_or_default();
                        c2.borrow().2.iter().position(|s| s.1 == cur).map_or(-1, |i| i as i32)
                    },
                    move |a, i| {
                        refresh(a, &c3);
                        let v = c3.borrow().2.get(i.max(0) as usize).filter(|_| i >= 0).cloned();
                        if let Some(v) = v
                            && let Some(nd) = node(a, id)
                        {
                            nd.params["asset"] = json!(v.1);
                            commit(a);
                        }
                    },
                );
            }
            "SubgraphOutput" | "Custom Function" => {
                if ty == "Custom Function" {
                    b.text_in(
                        "Name",
                        move |a| node(a, id).map(|n| pstr(n, "function", "MyFunction")).unwrap_or_default(),
                        move |a, v| {
                            if let Some(n) = node(a, id) {
                                n.params["function"] = json!(v);
                            }
                            edit(a);
                        },
                        false,
                    );
                    let file = pstr(&n, "mode", "String") == "File";
                    b.choice(
                        "Mode",
                        |_| vec!["String".into(), "File".into()],
                        move |a| node(a, id).is_some_and(|n| pstr(n, "mode", "String") == "File") as i32,
                        move |a, m| {
                            if let Some(n) = node(a, id) {
                                n.params["mode"] = json!(if m != 0 { "File" } else { "String" });
                            }
                            commit(a);
                        },
                    );
                    if file {
                        let t = b.text_in(
                            "File",
                            move |a| node(a, id).map(|n| pstr(n, "file", "")).unwrap_or_default(),
                            move |a, v| {
                                if let Some(n) = node(a, id) {
                                    n.params["file"] = json!(v);
                                }
                                edit(a);
                            },
                            false,
                        );
                        t.input().set_placeholder("Assets/Shaders/My.hlsl");
                        b.dyn_text(
                            move |a| {
                                let f = node(a, id).map(|n| pstr(n, "function", "MyFunction")).unwrap_or_default();
                                format!("The file defines: void {f}(inputs..., out outputs...)")
                            },
                            "ed-note",
                        );
                    } else {
                        let body = b.text_in(
                            "",
                            move |a| node(a, id).map(|n| pstr(n, "body", "")).unwrap_or_default(),
                            move |a, v| {
                                if let Some(n) = node(a, id) {
                                    n.params["body"] = json!(v);
                                }
                                edit(a);
                            },
                            false,
                        );
                        body.set_multiline(true);
                        body.add_class("sg-body");
                    }
                }
                let ports = |b: &mut Form<EditorApp>, key: &'static str, label: &'static str| {
                    b.text(label, "sg-title");
                    let count = n.params.get(key).and_then(Json::as_array).map_or(0, Vec::len);
                    fn port_at<'a>(a: &'a mut EditorApp, id: i32, key: &str, i: usize) -> Option<&'a mut Json> {
                        node(a, id)?.params.get_mut(key)?.as_array_mut()?.get_mut(i)
                    }
                    for i in 0..count {
                        b.begin_row("sg-row");
                        b.text_in(
                            "",
                            move |a| {
                                port_at(a, id, key, i)
                                    .map(|p| p.get("name").and_then(Json::as_str).unwrap_or("Port").to_string())
                                    .unwrap_or_default()
                            },
                            move |a, v| {
                                if let Some(p) = port_at(a, id, key, i) {
                                    p["name"] = json!(v);
                                }
                                edit(a);
                            },
                            false,
                        );
                        b.choice(
                            "",
                            |_| ["Float", "Vector2", "Vector3", "Vector4"].map(String::from).to_vec(),
                            move |a| {
                                port_at(a, id, key, i).and_then(|p| p.get("dims")?.as_i64()).unwrap_or(1) as i32 - 1
                            },
                            move |a, d| {
                                if let Some(p) = port_at(a, id, key, i) {
                                    p["dims"] = json!(d + 1);
                                }
                                commit(a);
                            },
                        );
                        b.btn(
                            "x",
                            move |a| {
                                if let Some(ports) =
                                    node(a, id).and_then(|n| n.params.get_mut(key)).and_then(Json::as_array_mut)
                                    && ports.try_remove(i).is_some()
                                {
                                    commit(a);
                                }
                            },
                            "ed-mini",
                        );
                        b.end();
                    }
                    b.btn(
                        &format!("+ {label}"),
                        move |a| {
                            if let Some(n) = node(a, id) {
                                if !n.params.get(key).is_some_and(Json::is_array) {
                                    n.params[key] = json!([]);
                                }
                                let l = n.params[key].as_array_mut().expect("array");
                                let name = format!("{}{}", &label[..3], l.len());
                                l.push(json!({"name": name, "dims": 1}));
                            }
                            commit(a);
                        },
                        "ed-mini",
                    );
                };
                if ty == "Custom Function" {
                    ports(b, "inputs", "Inputs");
                }
                ports(b, "outputs", "Outputs");
            }
            _ => {}
        }
        // Defaults of unconnected inputs (also edited by dragging the fields on the node).
        let mut header = false;
        for (i, p) in ins.iter().enumerate() {
            if p.dims <= 0 || !p.special.is_empty() {
                continue;
            }
            if !header {
                b.text("Input Defaults", "sg-title");
                header = true;
            }
            let key = format!("in.{}", p.name);
            let (dims, def) = (p.dims as usize, p.def);
            let k1 = key.clone();
            let read = move |a: &mut EditorApp| json_floats(node(a, id).and_then(|n| n.params.get(&k1)), def);
            let write = move |a: &mut EditorApp, v: [f32; 4]| {
                if let Some(n) = node(a, id) {
                    n.params[key.as_str()] = Json::Array(v.iter().take(dims).map(|x| f32_json(*x)).collect());
                }
                edit(a);
            };
            let field: Element = if dims == 1 {
                let read = std::rc::Rc::new(read);
                let r2 = read.clone();
                b.number(
                    &p.name,
                    false,
                    move |a| r2(a)[0] as f64,
                    move |a, x| {
                        let mut v = read(a);
                        v[0] = x as f32;
                        write(a, v);
                    },
                )
                .el()
            } else {
                json_vector_field(b, &p.name, dims, read, write).el()
            };
            let port = i as i32;
            b.show_if(field, move |a| a.graphs.shader_graph_window.graph.input_edge(id, port).is_none());
        }
        if !outs.is_empty() {
            b.begin_row("sg-row");
            b.btn(
                "Preview this node",
                move |a| {
                    a.graphs.shader_graph_window.preview_node = id;
                    a.graphs.shader_graph_window.preview_port = 0;
                },
                "",
            );
            if self.graphs.shader_graph_window.preview_node == id && outs.len() > 1 {
                let names: Vec<String> = outs.iter().map(|o| o.name.clone()).collect();
                let count = names.len() as i32;
                b.choice(
                    "",
                    move |_| names.clone(),
                    move |a| a.graphs.shader_graph_window.preview_port.min(count - 1),
                    |a, p| a.graphs.shader_graph_window.preview_port = p,
                );
            }
            b.end();
        }
    }

    fn build_shader_code_ui(&mut self, f: &mut Form<EditorApp>) {
        use_graph_styles(f);
        f.begin_toolbar();
        f.btn("Copy", |a| gui::set_clipboard_text(&a.graphs.shader_graph_window.code), "");
        f.end();
        f.begin_scroll("sg-code");
        let lbl = f.text("", "sg-code__text");
        let last = Cell::new((u64::MAX, 0usize));
        f.on_sync(move |a| {
            let s = &a.graphs.shader_graph_window;
            let key = (s.main_preview_version, s.code.len());
            if last.get() != key {
                last.set(key);
                lbl.set_text(&s.code);
            }
        });
        f.end();
    }

    /// The main and node previews of the side panel (render targets; drag the main preview to orbit).
    fn draw_shader_graph_previews(&mut self) {
        let ps = (ui::content_region_avail().x - 8.0).min(240.0);
        if ps < 16.0 || self.renderer.is_none() {
            return;
        }
        ui::separator_text("Main Preview");
        self.render_graph_preview(false, ps as u32);
        if let Some(rt) = &self.graphs.shader_graph_window.main_rt {
            let tex = zengine_editor_core::host::view_texture(&rt.unorm_view);
            // Drag to orbit.
            let d = ui::drag_image("##orbit", &tex, Vec2::new(ps, ps));
            if d.x != 0.0 || d.y != 0.0 {
                let s = &mut self.graphs.shader_graph_window;
                s.yaw += d.x * 0.5;
                s.pitch = (s.pitch + d.y * 0.5).clamp(-80.0, 80.0);
            }
        }
        let pn = self.graphs.shader_graph_window.preview_node;
        if pn >= 0 && self.graphs.shader_graph_window.graph.find(pn).is_some() {
            let title = {
                let e = self.engine.clone();
                let db = e.db().borrow();
                let g = &self.graphs.shader_graph_window.graph;
                node_title(g, g.find(pn).expect("node"), &db)
            };
            ui::separator_text(&format!("Node Preview: {title}"));
            let s2 = ps * 0.6;
            self.render_graph_preview(true, s2 as u32);
            if let Some(rt) = &self.graphs.shader_graph_window.node_rt {
                let tex = zengine_editor_core::host::view_texture(&rt.unorm_view);
                ui::image(&tex, Vec2::new(s2, s2), Vec2::default(), Vec2::new(1.0, 1.0));
            }
            ui::same_line();
            if ui::small_button("Close##np") {
                self.graphs.shader_graph_window.preview_node = -1;
            }
        }
    }

    /// A new shader graph (`subgraph`, or a `target` "Lit" / "Unlit" graph with a Base Color property feeding the
    /// surface): the asset's path.
    fn create_shader_graph_asset(&mut self, folder: &str, subgraph: bool, target: &str) -> String {
        let mut g = ShaderGraph::new_graph(subgraph);
        g.target = target.to_string();
        if !subgraph {
            // A starting point: a color property feeding the surface.
            g.properties.push(SGProperty {
                name: "_BaseColor".into(),
                display: "Base Color".into(),
                prop_type: PropertyType::Color,
                value: [0.8, 0.8, 0.8, 1.0],
                ..Default::default()
            });
            let p = g.add_node("Property", 120.0, 140.0);
            if let Some(n) = g.find_mut(p) {
                n.params["property"] = json!("_BaseColor");
            }
            let out = g.nodes[0].id;
            g.connect(p, 0, out, 0, &zengine_render::shadergraph::no_subgraphs);
        }
        let mut db = self.db();
        let (base, ext) =
            if subgraph { ("NewSubGraph", ".shadersubgraph") } else { ("NewShaderGraph", ".shadergraph") };
        let path = db.unique_path(folder, base, ext);
        let _ =
            files::write_text_file(db.absolute_path(&path), &(zengine_editor_core::json_dump(&g.to_json(), 2) + "\n"));
        db.refresh();
        path
    }
}
