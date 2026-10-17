//! The Shader Graph editor (C++ `ShaderGraphWindow.cpp`, FR-GFX-06): node canvas (pan, connect, move, delete, inline
//! input defaults), blackboard (graph settings, properties, keywords), node inspector, main / node previews rendered
//! with the renderer, its own undo stack, and the generated code window. Opens .shadergraph and .shadersubgraph
//! assets; saves them with 2-space indentation like the C++ editor.
//!
//! Automation: `"create-graph:<sub|unlit|lit>"`, `"graph-add:<type>|x y"`, "graph-connect:a b c d",
//! `"graph-preview:<node>"`, "graph-save" (`"open-graph:<path>"` is in `automation`).

use std::sync::Arc;

use zengine_assets::{AssetDatabase, Material};
use zengine_core::{Json, files};
use zengine_math::{Color, Mat4, Quat, Vec2, Vec3};
use zengine_render::shader::{PropertyType, ShaderAsset};
use zengine_render::shadergraph::{
    SGKeyword, SGNode, SGPort, SGProperty, ShaderGraph, database_loader, generate_shader, shader_graph_node_types,
};
use zengine_render::{RenderTarget, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{Light, MeshRenderer};
use zengine_ui::uitk::{Cursor, Element, Key, MenuItem, StyleSheet};
use serde_json::json;

use crate::app::EditorApp;
use crate::form::Form;
use crate::gui;
use crate::host::DragPayload;
use crate::imtk::ui;
use crate::menu;
use crate::panels::canvas_uitk::Canvas;
use crate::panels::timeline_uitk::{f32_json, json_color_field, json_floats, json_vector_field};

const NODE_WIDTH: f32 = 190.0;
const TITLE_H: f32 = 22.0;
const ROW_H: f32 = 20.0;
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

/// C++ `GraphEditorState` (+ `graphValueEdit_`).
pub struct State {
    pub open: bool,
    pub dirty: bool,
    pub show_code: bool,
    pub moved: bool,
    pub panned: bool,
    pub pending_commit: bool,
    pub want_undo: bool,
    pub want_redo: bool,
    pub path: String,
    pub code: String,
    pub graph: ShaderGraph,
    pub last_saved: Json,
    pub last_state: Json,
    pub undo: Vec<Json>,
    pub redo: Vec<Json>,
    pub pan: Vec2,
    pub add_at: Vec2,
    pub selected: i32,
    pub drag_from_node: i32,
    pub drag_from_port: i32,
    pub connect_from_node: i32,
    pub connect_from_port: i32,
    pub preview_node: i32,
    pub preview_port: i32,
    /// Canvas interaction: node being moved, inline field being dragged, node of the context menu.
    pub drag_node: i32,
    pub field_node: i32,
    pub field_port: i32,
    pub field_comp: i32,
    pub ctx_node: i32,
    pub field_start_x: f32,
    pub field_start_v: f32,
    pub right_pending: bool,
    pub yaw: f32,
    pub pitch: f32,
    pub version: u64,
    pub main_preview_version: u64,
    pub node_preview_version: u64,
    pub node_preview_key: i32,
    pub errors: Vec<String>,
    pub preview_keywords: Vec<String>,
    pub preview_scene: Option<Scene>,
    pub main_rt: Option<RenderTarget>,
    pub node_rt: Option<RenderTarget>,
    /// A value edit by the toolkit panels this frame (C++ `graphValueEdit_`).
    pub value_edit: bool,
    pub canvas: Canvas,
    pub drag_installed: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            open: false,
            dirty: false,
            show_code: false,
            moved: false,
            panned: false,
            pending_commit: false,
            want_undo: false,
            want_redo: false,
            path: String::new(),
            code: String::new(),
            graph: ShaderGraph::new_graph(false),
            last_saved: Json::Null,
            last_state: Json::Null,
            undo: Vec::new(),
            redo: Vec::new(),
            pan: Vec2::new(40.0, 40.0),
            add_at: Vec2::default(),
            selected: -1,
            drag_from_node: -1,
            drag_from_port: 0,
            connect_from_node: -1,
            connect_from_port: 0,
            preview_node: -1,
            preview_port: 0,
            drag_node: -1,
            field_node: -1,
            field_port: 0,
            field_comp: 0,
            ctx_node: -1,
            field_start_x: 0.0,
            field_start_v: 0.0,
            right_pending: false,
            yaw: 25.0,
            pitch: 15.0,
            version: 1,
            main_preview_version: 0,
            node_preview_version: 0,
            node_preview_key: -1,
            errors: Vec::new(),
            preview_keywords: Vec::new(),
            preview_scene: None,
            main_rt: None,
            node_rt: None,
            value_edit: false,
            canvas: Canvas::new("Shader Graph"),
            drag_installed: false,
        }
    }
}

fn category_color(ty: &str) -> gui::Col32 {
    match shader_graph_node_types().iter().find(|t| t.node_type == ty) {
        Some(t) => match t.category.as_str() {
            "Input" => gui::rgba(60, 120, 70, 255),
            "Texture" => gui::rgba(110, 70, 140, 255),
            "Math" => gui::rgba(55, 90, 150, 255),
            "Channel" => gui::rgba(150, 100, 40, 255),
            "Procedural" => gui::rgba(40, 120, 120, 255),
            _ => gui::rgba(90, 90, 100, 255),
        },
        None => gui::rgba(150, 60, 60, 255), // outputs
    }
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
    id: i32,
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
            NodeInfo { id: n.id, title: node_title(g, n, db), height: TITLE_H + rows as f32 * ROW_H + 6.0, ins, outs }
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
}

impl EditorApp {
    pub fn shader_graph_open(&self) -> bool {
        self.shader_graph_window.open
    }

    pub fn open_shader_graph(&mut self, path: &str) {
        let file = self.db().absolute_path(path);
        let g = files::read_text_file(&file)
            .ok()
            .and_then(|t| serde_json::from_str::<Json>(&t).ok())
            .and_then(|j| ShaderGraph::from_json(&j));
        let Some(g) = g else {
            self.set_status(&format!("Not a shader graph: {path}"), 0);
            return;
        };
        if self.shader_graph_window.dirty && self.shader_graph_window.path != path {
            self.save_shader_graph();
        }
        let canvas = std::mem::take(&mut self.shader_graph_window.canvas);
        let drag_installed = self.shader_graph_window.drag_installed;
        let saved = g.to_json();
        self.shader_graph_window = State {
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

    pub fn save_shader_graph(&mut self) {
        let s = &self.shader_graph_window;
        if s.path.is_empty() {
            return;
        }
        let file = self.db().absolute_path(&s.path);
        let j = s.graph.to_json();
        if files::write_text_file(&file, &(crate::json_dump(&j, 2) + "\n")).is_ok() {
            let s = &mut self.shader_graph_window;
            s.dirty = false;
            s.last_saved = j;
            let msg = format!("Saved {}", s.path);
            self.set_status(&msg, 0);
        }
    }

    /// One undo step of the graph (the state before is kept).
    pub fn graph_commit(&mut self) {
        let s = &mut self.shader_graph_window;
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
    pub fn create_graph_node(&mut self, created: &str) {
        let e = self.engine.clone();
        let db = e.db().borrow();
        let loader = database_loader(&db);
        let s = &mut self.shader_graph_window;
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
        s.selected = id;
        drop(loader);
        drop(db);
        self.graph_commit();
    }

    fn open_add_node_menu(&mut self) {
        let mut items: Vec<(String, Json)> = Vec::new();
        for cat in ["Input", "Texture", "Math", "Channel", "Procedural", "Utility"] {
            for t in shader_graph_node_types().iter().filter(|t| t.category == cat) {
                items.push((format!("{cat} / {}", t.node_type), json!(t.node_type)));
            }
        }
        for p in &self.shader_graph_window.graph.properties {
            items.push((format!("Property / {}", p.name), json!(format!("Property:{}", p.name))));
        }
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
        let e = self.engine.clone();
        let Some(r) = self.renderer.as_mut() else { return };
        let s = &mut self.shader_graph_window;
        let (shader_ref, mat_ref) =
            if node { (NODE_SHADER_REF, NODE_MATERIAL_REF) } else { (MAIN_SHADER_REF, MAIN_MATERIAL_REF) };
        let built = if node { s.node_preview_version } else { s.main_preview_version };
        let key = s.preview_node * 16 + s.preview_port;
        if built != s.version || (node && s.node_preview_key != key) {
            if node {
                s.node_preview_version = s.version;
                s.node_preview_key = key;
            } else {
                s.main_preview_version = s.version;
            }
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
                s.code = out.shader_text.clone();
                s.errors = out.errors.clone();
                for err in &sh.errors {
                    if !s.errors.contains(err) {
                        s.errors.push(err.clone());
                    }
                }
            }
            let version = s.version * 2 + node as u64 + ((s.preview_node.max(0) as u64) << 32);
            r.shaders().register_transient(shader_ref, Some(Arc::new(sh)), version);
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
        let rt = if node { &mut s.node_rt } else { &mut s.main_rt };
        match rt {
            Some(t) => {
                if t.width != size || t.height != size {
                    t.resize(&r.gpu().device, size, size);
                }
            }
            None => *rt = Some(r.create_render_target(size, size)),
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
        let rt = rt.as_mut().expect("target");
        r.render_scene(&mut e.db().borrow_mut(), scene, &vp, rt);
        r.restore_stats(keep);
    }

    pub fn draw_shader_graph_window(&mut self) {
        self.dock_window(
            "Shader Graph###ShaderGraph",
            Vec2::new(1200.0, 720.0),
            |a| &mut a.shader_graph_window.open,
            |app| app.draw_shader_graph_content(),
        );
        if self.shader_graph_window.show_code {
            self.dock_window(
                "Generated Shader Code",
                Vec2::new(640.0, 560.0),
                |a| &mut a.shader_graph_window.show_code,
                |app| app.toolkit_window("Generated Shader Code", |f, a| a.build_shader_code_ui(f), None, 0.0, 0.0),
            );
        }
        // Closing keeps the work.
        if !self.shader_graph_window.open && self.shader_graph_window.dirty {
            self.save_shader_graph();
        }
    }

    fn draw_shader_graph_content(&mut self) {
        if self.shader_graph_window.last_state.is_null() {
            self.shader_graph_window.last_state = self.shader_graph_window.graph.to_json();
        }
        let focused = gui::is_window_focused();
        let io = gui::io();

        // ---- toolbar: a UI Toolkit strip
        self.toolkit_window("Shader Graph Toolbar", |f, a| a.build_shader_graph_toolbar_ui(f), None, 24.0, 0.0);
        if focused && io.key_ctrl && gui::is_key_pressed(gui::letter('S'), false) {
            self.save_shader_graph();
        }
        let s = &mut self.shader_graph_window;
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
        if !self.shader_graph_window.drag_installed
            && let Some(host) = self.uitk_windows.get_mut("Shader Graph Blackboard").and_then(|w| w.host_mut())
        {
            // Properties drag onto the canvas to create Property nodes.
            self.shader_graph_window.drag_installed = true;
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
        let mut delete_node = -1;
        let mut open_add = false;
        let mut changed = false;
        let mut canvas = std::mem::take(&mut self.shader_graph_window.canvas);
        canvas.draw("##canvas", Vec2::new(canvas_w, avail.y), |dl| {
            changed = self.draw_graph_canvas(dl, &mut delete_node, &mut open_add);
        });
        self.shader_graph_window.canvas = canvas;
        if open_add {
            self.open_add_node_menu();
        }
        if delete_node >= 0 {
            let s = &mut self.shader_graph_window;
            let fixed =
                s.graph.find(delete_node).is_none_or(|n| n.node_type == "Master" || n.node_type == "SubgraphOutput");
            if !fixed {
                s.graph.remove_node(delete_node);
                if s.preview_node == delete_node {
                    s.preview_node = -1;
                }
                s.selected = -1;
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
        let s = &mut self.shader_graph_window;
        if std::mem::take(&mut s.value_edit) {
            changed = true;
        }
        if changed {
            s.dirty = true;
            s.version += 1;
        }
        if changed || s.pending_commit {
            // Value edits become one undo step when the mouse is released.
            s.pending_commit = true;
            if !gui::is_mouse_down(0) && !gui::want_text_input() {
                s.pending_commit = false;
                self.graph_commit();
            }
        }
    }

    /// The node canvas: drawing and interaction. True when an inline value changed (committed on release).
    fn draw_graph_canvas(&mut self, dl: &mut Canvas, delete_node: &mut i32, open_add: &mut bool) -> bool {
        let e = self.engine.clone();
        let db = e.db().borrow();
        let loader = database_loader(&db);
        let mut changed = false;
        let (c0, csize, m) = (dl.origin(), dl.size(), dl.mouse);
        let s = &mut self.shader_graph_window;
        // Pan: middle drag, or right drag that did not start a link.
        if dl.dragging(2, 6.0) || (dl.dragging(1, 6.0) && s.drag_from_node < 0) {
            s.pan.x += dl.mouse_delta.x;
            s.pan.y += dl.mouse_delta.y;
            s.panned = true;
        }
        let origin = Vec2::new(c0.x + s.pan.x, c0.y + s.pan.y);
        let infos = node_infos(&s.graph, &db);
        let info = |id: i32| infos.iter().find(|i| i.id == id);
        let port_pos = |n: &SGNode, port: i32, output: bool| {
            Vec2::new(
                origin.x + n.x + if output { NODE_WIDTH } else { 0.0 },
                origin.y + n.y + TITLE_H + port as f32 * ROW_H + ROW_H * 0.5 + 3.0,
            )
        };
        // Inline default of an unconnected input: the field's span (None when the row has no room).
        let field_of = |g: &ShaderGraph, n: &SGNode, ni: &NodeInfo, i: usize, dl: &Canvas| -> Option<Field> {
            let p = &ni.ins[i];
            if g.input_edge(n.id, i as i32).is_some() || p.dims <= 0 || !p.special.is_empty() {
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
            f.x0 = pp.x + 14.0 + dl.calc_text_size(&p.name).x;
            f.x1 = origin.x + n.x + if i < ni.outs.len() { NODE_WIDTH * 0.5 } else { NODE_WIDTH - 6.0 };
            f.y = pp.y;
            (f.x1 - f.x0 >= 24.0).then_some(f)
        };

        // ---- hit testing (the top-most node first)
        let (mut hit, mut hit_node, mut hit_port, mut hit_comp) = (Hit::None, -1, -1, -1);
        if dl.hovered {
            for (k, n) in s.graph.nodes.iter().enumerate().rev() {
                let ni = &infos[k];
                for i in 0..ni.ins.len() {
                    let pp = port_pos(n, i as i32, false);
                    if (m.x - pp.x).abs() <= 7.0 && (m.y - pp.y).abs() <= 7.0 {
                        (hit, hit_node, hit_port) = (Hit::In, n.id, i as i32);
                        break;
                    }
                    if let Some(f) = field_of(&s.graph, n, ni, i, dl)
                        && m.x >= f.x0
                        && m.x < f.x1
                        && (m.y - f.y).abs() <= 8.0
                    {
                        (hit, hit_node, hit_port) = (Hit::Field, n.id, i as i32);
                        hit_comp = (((m.x - f.x0) / ((f.x1 - f.x0) / f.dims as f32)) as i32).clamp(0, f.dims - 1);
                        break;
                    }
                }
                if hit == Hit::None {
                    for o in 0..ni.outs.len() {
                        let pp = port_pos(n, o as i32, true);
                        if (m.x - pp.x).abs() <= 7.0 && (m.y - pp.y).abs() <= 7.0 {
                            (hit, hit_node, hit_port) = (Hit::Out, n.id, o as i32);
                            break;
                        }
                    }
                }
                if hit != Hit::None {
                    break;
                }
                let (ax, ay) = (origin.x + n.x, origin.y + n.y);
                if m.x >= ax && m.x < ax + NODE_WIDTH && m.y >= ay && m.y < ay + ni.height {
                    hit = if m.y < ay + TITLE_H { Hit::Title } else { Hit::Body };
                    hit_node = n.id;
                    break;
                }
            }
        }

        // ---- drawing
        let c1 = Vec2::new(c0.x + csize.x, c0.y + csize.y);
        dl.add_rect_filled(c0, c1, gui::rgba(28, 29, 33, 255), 0.0);
        let grid = gui::rgba(40, 42, 47, 255);
        let mut x = s.pan.x % 32.0;
        while x < csize.x {
            dl.add_line(Vec2::new(c0.x + x, c0.y), Vec2::new(c0.x + x, c1.y), grid, 1.0);
            x += 32.0;
        }
        let mut y = s.pan.y % 32.0;
        while y < csize.y {
            dl.add_line(Vec2::new(c0.x, c0.y + y), Vec2::new(c1.x, c0.y + y), grid, 1.0);
            y += 32.0;
        }
        // Links.
        for ed in &s.graph.edges {
            let (Some(a), Some(b)) = (s.graph.find(ed.from_node), s.graph.find(ed.to_node)) else { continue };
            let (p0, p1) = (port_pos(a, ed.from_port, true), port_pos(b, ed.to_port, false));
            let col = info(a.id)
                .and_then(|i| i.outs.get(ed.from_port.max(0) as usize))
                .map_or(gui::rgba(200, 200, 200, 255), |p| port_color(p.dims));
            let dx = 40.0f32.max((p1.x - p0.x).abs() * 0.5);
            dl.add_bezier_cubic(p0, Vec2::new(p0.x + dx, p0.y), Vec2::new(p1.x - dx, p1.y), p1, col, 2.5);
        }
        // Nodes.
        for (k, n) in s.graph.nodes.iter().enumerate() {
            let ni = &infos[k];
            let a = Vec2::new(origin.x + n.x, origin.y + n.y);
            let b = Vec2::new(a.x + NODE_WIDTH, a.y + ni.height);
            if b.x < c0.x || a.x > c1.x || b.y < c0.y || a.y > c1.y {
                continue;
            }
            let sel = s.selected == n.id;
            let cc = category_color(&n.node_type);
            dl.add_rect_filled(a, b, gui::rgba(48, 50, 56, 245), 6.0);
            dl.add_rect_filled(a, Vec2::new(b.x, a.y + TITLE_H), cc, 6.0);
            // Square lower corners.
            dl.add_rect_filled(Vec2::new(a.x, a.y + TITLE_H - 6.0), Vec2::new(b.x, a.y + TITLE_H), cc, 0.0);
            let border = if sel { gui::rgba(255, 200, 80, 255) } else { gui::rgba(20, 20, 24, 255) };
            dl.add_rect(a, b, border, 6.0, if sel { 2.0 } else { 1.0 });
            dl.add_text(Vec2::new(a.x + 8.0, a.y + 4.0), gui::rgba(240, 240, 245, 255), &ni.title);
            if s.preview_node == n.id {
                dl.add_text(Vec2::new(b.x - 18.0, a.y + 4.0), gui::rgba(255, 220, 120, 255), "P");
            }
            // Inputs (with inline defaults when not connected).
            for (i, p) in ni.ins.iter().enumerate() {
                let pp = port_pos(n, i as i32, false);
                let connected = s.graph.input_edge(n.id, i as i32).is_some();
                let pc = port_color(p.dims);
                if connected {
                    dl.add_circle_filled(pp, 5.0, pc);
                } else {
                    dl.add_circle(pp, 5.0, pc, 1.5);
                }
                if hit == Hit::In && hit_node == n.id && hit_port == i as i32 {
                    dl.add_circle(pp, 7.5, gui::rgba(255, 255, 255, 160), 1.0);
                }
                dl.add_text(Vec2::new(pp.x + 9.0, pp.y - 7.0), gui::rgba(210, 210, 215, 255), &p.name);
                let Some(f) = field_of(&s.graph, n, ni, i, dl) else { continue };
                let cw = (f.x1 - f.x0) / f.dims as f32;
                for c in 0..f.dims {
                    let fa = Vec2::new(f.x0 + c as f32 * cw, f.y - 8.0);
                    let fb = Vec2::new(f.x0 + (c + 1) as f32 * cw - 2.0, f.y + 8.0);
                    let active = s.field_node == n.id && s.field_port == i as i32 && s.field_comp == c;
                    let over = hit == Hit::Field && hit_node == n.id && hit_port == i as i32 && hit_comp == c;
                    let bg = if active {
                        gui::rgba(58, 74, 105, 255)
                    } else if over {
                        gui::rgba(44, 46, 54, 255)
                    } else {
                        gui::rgba(32, 33, 38, 255)
                    };
                    dl.add_rect_filled(fa, fb, bg, 3.0);
                    let v = f.v[c as usize];
                    let txt = if f.dims == 1 { format!("{v:.2}") } else { format!("{v:.1}") };
                    let ts = dl.calc_text_size(&txt);
                    dl.push_clip_rect(fa, fb);
                    dl.add_text(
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
                dl.add_circle_filled(pp, 5.0, port_color(p.dims));
                if hit == Hit::Out && hit_node == n.id && hit_port == o as i32 {
                    dl.add_circle(pp, 7.5, gui::rgba(255, 255, 255, 160), 1.0);
                }
                let ts = dl.calc_text_size(&p.name);
                dl.add_text(Vec2::new(pp.x - 9.0 - ts.x, pp.y - 7.0), gui::rgba(210, 210, 215, 255), &p.name);
            }
        }
        // Link being dragged.
        if s.drag_from_node >= 0
            && let Some(a) = s.graph.find(s.drag_from_node)
        {
            let (p0, p1) = (port_pos(a, s.drag_from_port, true), m);
            let dx = 40.0f32.max((p1.x - p0.x).abs() * 0.5);
            dl.add_bezier_cubic(
                p0,
                Vec2::new(p0.x + dx, p0.y),
                Vec2::new(p1.x - dx, p1.y),
                p1,
                gui::rgba(255, 255, 255, 200),
                2.0,
            );
        }
        if dl.drag_over().get("type").and_then(Json::as_str) == Some("sgProperty") {
            dl.add_rect(c0, c1, gui::rgba(90, 160, 255, 200), 0.0, 2.0);
        }
        dl.add_text(
            Vec2::new(c0.x + 8.0, c1.y - 20.0),
            gui::rgba(120, 120, 130, 255),
            "Right-click: add node   Drag output -> input: connect   Drag a field: edit   Middle/right drag: pan   Del: \
             delete",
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
                    s.selected = hit_node;
                    s.field_node = hit_node;
                    s.field_port = hit_port;
                    s.field_comp = hit_comp;
                    s.field_start_x = m.x;
                    s.field_start_v = 0.0;
                    if let (Some(n), Some(ni)) = (s.graph.find(hit_node), info(hit_node))
                        && let Some(f) = field_of(&s.graph, n, ni, hit_port as usize, dl)
                    {
                        s.field_start_v = f.v[hit_comp as usize];
                    }
                }
                Hit::Title | Hit::Body => {
                    s.selected = hit_node;
                    s.drag_node = hit_node;
                }
                Hit::None => s.selected = -1,
            }
        }
        // Moving a node by its title or body.
        if s.drag_node >= 0 {
            if !dl.down(0) {
                s.drag_node = -1;
                if s.moved {
                    s.moved = false;
                    commit = true;
                }
            } else if dl.dragging(0, 2.0) && (dl.mouse_delta.x != 0.0 || dl.mouse_delta.y != 0.0) {
                let d = dl.mouse_delta;
                if let Some(n) = s.graph.find_mut(s.drag_node) {
                    n.x += d.x;
                    n.y += d.y;
                    s.moved = true;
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
                        && let Some(mut f) = field_of(&s.graph, &n, ni, s.field_port as usize, dl)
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
        // Right button: on a node its menu, on empty space (without panning) the add-node menu.
        if dl.clicked(1) {
            s.right_pending = hit_node < 0;
            if hit_node >= 0 {
                s.selected = hit_node;
                s.ctx_node = hit_node;
                menu::open_popup("##nodectx");
            }
        }
        if dl.released(1) {
            if s.right_pending && !s.panned {
                s.add_at = Vec2::new(m.x - origin.x, m.y - origin.y);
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
                s.add_at = Vec2::new(m.x - origin.x, m.y - origin.y);
                s.connect_from_node = s.drag_from_node;
                s.connect_from_port = s.drag_from_port;
                *open_add = true;
            }
            s.drag_from_node = -1;
        }
        if menu::begin_popup("##nodectx") {
            let ctx = s.ctx_node;
            if let Some(n) = s.graph.find(ctx).cloned() {
                let fixed = n.node_type == "Master" || n.node_type == "SubgraphOutput";
                let has_outs = info(ctx).is_some_and(|i| !i.outs.is_empty());
                if has_outs && menu::menu_item("Preview this node", None, false, true) {
                    s.preview_node = n.id;
                    s.preview_port = 0;
                }
                if !fixed && menu::menu_item("Delete", Some("Del"), false, true) {
                    *delete_node = n.id;
                }
                if !fixed && menu::menu_item("Duplicate", None, false, true) {
                    let id = s.graph.add_node(&n.node_type, n.x + 30.0, n.y + 30.0);
                    if let Some(nn) = s.graph.find_mut(id) {
                        nn.params = n.params.clone();
                    }
                    s.selected = id;
                    commit = true;
                }
            }
            menu::end_popup();
        }
        if dl.focused && s.selected >= 0 && dl.key_pressed(Key::Delete) {
            *delete_node = s.selected;
        }
        // Properties dragged from the blackboard become Property nodes.
        let drop = dl.dropped().clone();
        if drop.get("type").and_then(Json::as_str) == Some("sgProperty") {
            let id = s.graph.add_node("Property", m.x - origin.x, m.y - origin.y);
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

    pub fn shader_graph_test_command(&mut self, c: &str) -> bool {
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
        let open = self.shader_graph_window.open;
        if let Some(a) = c.strip_prefix("graph-add:")
            && open
        {
            // graph-add:<type>|x y (selects the new node)
            let (ty, rest) = a.split_once('|').unwrap_or((a, ""));
            let v: Vec<f32> = rest.split_whitespace().map_while(|x| x.parse().ok()).collect();
            let (x, y) = (v.first().copied().unwrap_or(0.0), v.get(1).copied().unwrap_or(0.0));
            self.shader_graph_window.selected = self.shader_graph_window.graph.add_node(ty, x, y);
            self.graph_commit();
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
                    self.shader_graph_window.graph.connect(v[0], v[1], v[2], v[3], &loader)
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
            self.shader_graph_window.preview_node = a.trim().parse().unwrap_or(0);
            return true;
        }
        false
    }
}

// ------------------------------------------------------------------ UI Toolkit panels

const GRAPH_USS: &str = r#"
.sg-bar { flex-direction: row; align-items: center; flex-grow: 1; padding: 0 4px; background-color: #3C3C3C; }
.sg-bar .unity-button { min-height: 18px; margin: 0 2px; padding: 0 8px; flex-shrink: 0; }
.sg-bar .unity-toggle { margin: 0 6px 0 4px; flex-grow: 0; flex-shrink: 0; }
.sg-bar .unity-toggle .unity-toggle__input { flex-grow: 0; }
.sg-path { color: #B8B8B8; padding: 0 8px 0 2px; flex-shrink: 1; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.sg-panel { flex-grow: 1; background-color: #282828; border-width: 1px; border-color: #232323; }
.sg-panel .unity-base-field__label { width: 80px; min-width: 50px; }
.sg-title { -unity-font-style: bold; padding: 6px 4px 2px 4px; color: #C8C8C8; border-bottom-width: 1px; border-color: #474747; margin-bottom: 3px; }
.sg-row { flex-direction: row; align-items: center; flex-shrink: 0; margin: 1px 0; }
.sg-row > .unity-base-field { flex-grow: 1; flex-shrink: 1; min-width: 30px; margin: 0 2px; }
.sg-row .unity-base-field__label { width: auto; min-width: 0; }
.sg-row .unity-toggle { flex-grow: 0; }
.sg-error { color: #FF7366; white-space: normal; padding: 2px 4px; }
.sg-body .unity-text-input { min-height: 110px; }
.sg-code { flex-grow: 1; background-color: #282828; }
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
    a.shader_graph_window.graph.properties.get_mut(i)
}

/// Node `id` of the graph.
fn node(a: &mut EditorApp, id: i32) -> Option<&mut SGNode> {
    a.shader_graph_window.graph.find_mut(id)
}

fn edit(a: &mut EditorApp) {
    a.shader_graph_window.value_edit = true;
}

impl EditorApp {
    fn build_shader_graph_toolbar_ui(&mut self, f: &mut Form<EditorApp>) {
        use_graph_styles(f);
        f.begin_box("sg-bar");
        f.dyn_text(
            |a| format!("{}{}", a.shader_graph_window.path, if a.shader_graph_window.dirty { " *" } else { "" }),
            "sg-path",
        );
        f.btn("Save", |a| a.save_shader_graph(), "");
        let undo = f.btn("Undo", |a| a.shader_graph_window.want_undo = true, "");
        f.enable_if(undo, |a| !a.shader_graph_window.undo.is_empty());
        let redo = f.btn("Redo", |a| a.shader_graph_window.want_redo = true, "");
        f.enable_if(redo, |a| !a.shader_graph_window.redo.is_empty());
        f.bool_at("", |a| &mut a.shader_graph_window.show_code).set_text("Generated Code");
        f.end();
    }

    fn build_shader_graph_blackboard_ui(&mut self, f: &mut Form<EditorApp>) {
        use_graph_styles(f);
        f.begin_scroll("sg-panel");
        f.rebuilding(
            |a| {
                let g = &a.shader_graph_window.graph;
                let mut k = format!("{}|{}|", g.subgraph as i32, g.properties.len());
                for p in &g.properties {
                    k += &format!("{}{},", p.name, prop_type_index(p.prop_type));
                }
                k += "|";
                for kw in &g.keywords {
                    k += &format!("{},", kw.name);
                }
                k
            },
            |b, app| app.build_blackboard_block(b),
            "",
        );
        f.end();
    }

    fn build_blackboard_block(&mut self, b: &mut Form<EditorApp>) {
        let g = self.shader_graph_window.graph.clone();
        if !g.subgraph {
            b.text("Graph", "sg-title");
            b.choice(
                "Target",
                |_| vec!["Lit".into(), "Unlit".into()],
                |a| (a.shader_graph_window.graph.target == "Unlit") as i32,
                |a, i| {
                    a.shader_graph_window.graph.target = if i == 1 { "Unlit" } else { "Lit" }.into();
                    a.graph_commit();
                },
            );
            b.choice_at_with(
                "Cull",
                vec!["Off".into(), "Front".into(), "Back".into()],
                |a| &mut a.shader_graph_window.graph.cull,
                |a| a.graph_commit(),
            );
            b.bool_at_with("Transparent", |a| &mut a.shader_graph_window.graph.transparent, |a| a.graph_commit());
            b.bool_at_with("Alpha Clip", |a| &mut a.shader_graph_window.graph.alpha_clip, |a| a.graph_commit());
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
                    for n in &mut a.shader_graph_window.graph.nodes {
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
                edit(a);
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
                PropertyType::Texture => {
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
                    let ps = &mut a.shader_graph_window.graph.properties;
                    if i < ps.len() {
                        ps.remove(i);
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
                            let gg = &mut a.shader_graph_window.graph;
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
                move |a| a.shader_graph_window.preview_keywords.contains(&n1),
                move |a, v| {
                    let pk = &mut a.shader_graph_window.preview_keywords;
                    if v {
                        pk.push(n2.clone());
                    } else {
                        pk.retain(|k| *k != n2);
                    }
                    a.shader_graph_window.version += 1;
                },
            );
            on.set_tooltip("Enabled in the preview");
            b.text(&kw.name, "ed-cell ed-cell--grow");
            b.btn(
                "x",
                move |a| {
                    let kws = &mut a.shader_graph_window.graph.keywords;
                    if i < kws.len() {
                        kws.remove(i);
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
                a.shader_graph_window.graph.keywords.push(SGKeyword { name: v, shader_feature: false });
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
                let s = &a.shader_graph_window;
                let g = &s.graph;
                let mut k = format!("{}|{}|", s.selected, s.preview_node);
                if let Some(n) = g.find(s.selected) {
                    let outs = g.outputs(n, &database_loader(&db)).len();
                    k += &format!("{}|{}|{}", n.node_type, pstr(n, "mode", ""), outs);
                    for key in ["inputs", "outputs"] {
                        if let Some(l) = n.params.get(key).and_then(Json::as_array) {
                            k += &l.len().to_string();
                        }
                    }
                }
                for p in &g.properties {
                    k += &format!("|{}", p.name);
                }
                for kw in &g.keywords {
                    k += &format!("#{}", kw.name);
                }
                k
            },
            |b, app| app.build_graph_inspector_block(b),
            "",
        );
        // Previews (render targets) and errors.
        f.imgui(|a| a.draw_shader_graph_previews());
        f.rebuilding(
            |a| {
                let mut k: String = a.shader_graph_window.errors.iter().map(|e| format!("{e}\n")).collect();
                k += &a.graph_render_error();
                k
            },
            |b, app| {
                let rerr = app.graph_render_error();
                let errors = app.shader_graph_window.errors.clone();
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
        let p = format!("{}#main", self.shader_graph_window.path);
        self.renderer.as_ref().map(|r| r.shader_error(&p).to_string()).unwrap_or_default()
    }

    fn build_graph_inspector_block(&mut self, b: &mut Form<EditorApp>) {
        let e = self.engine.clone();
        let g = self.shader_graph_window.graph.clone();
        let Some(n) = g.find(self.shader_graph_window.selected).cloned() else {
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
                b.choice(
                    "Space",
                    |_| vec!["World".into(), "Object".into()],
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
                    let g = &a.shader_graph_window.graph;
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
                let subs = |a: &EditorApp| -> Vec<(String, String)> {
                    let own = a.shader_graph_window.path.clone();
                    a.db()
                        .all()
                        .iter()
                        .filter(|r| r.path.ends_with(".shadersubgraph") && r.path.len() > 15 && r.path != own)
                        .map(|r| (r.path.clone(), r.guid.to_string()))
                        .collect()
                };
                b.choice(
                    "Asset",
                    move |a| subs(a).into_iter().map(|s| s.0).collect(),
                    move |a| {
                        let cur = node(a, id).map(|n| pstr(n, "asset", "")).unwrap_or_default();
                        subs(a).iter().position(|s| s.1 == cur).map_or(-1, |i| i as i32)
                    },
                    move |a, i| {
                        let s = subs(a);
                        if let Some(v) = s.get(i.max(0) as usize).filter(|_| i >= 0).cloned()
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
                                if let Some(l) =
                                    node(a, id).and_then(|n| n.params.get_mut(key)).and_then(Json::as_array_mut)
                                    && i < l.len()
                                {
                                    l.remove(i);
                                }
                                commit(a);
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
            b.show_if(field, move |a| a.shader_graph_window.graph.input_edge(id, port).is_none());
        }
        if !outs.is_empty() {
            b.begin_row("sg-row");
            b.btn(
                "Preview this node",
                move |a| {
                    a.shader_graph_window.preview_node = id;
                    a.shader_graph_window.preview_port = 0;
                },
                "",
            );
            if self.shader_graph_window.preview_node == id && outs.len() > 1 {
                let names: Vec<String> = outs.iter().map(|o| o.name.clone()).collect();
                let count = names.len() as i32;
                b.choice(
                    "",
                    move |_| names.clone(),
                    move |a| a.shader_graph_window.preview_port.min(count - 1),
                    |a, p| a.shader_graph_window.preview_port = p,
                );
            }
            b.end();
        }
    }

    fn build_shader_code_ui(&mut self, f: &mut Form<EditorApp>) {
        use_graph_styles(f);
        f.begin_toolbar();
        f.btn("Copy", |a| gui::set_clipboard_text(&a.shader_graph_window.code), "");
        f.end();
        f.begin_scroll("sg-code");
        f.dyn_text(|a| a.shader_graph_window.code.clone(), "sg-code__text");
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
        if let Some(rt) = &self.shader_graph_window.main_rt {
            let tex = crate::host::view_texture(&rt.unorm_view);
            // Drag to orbit.
            let d = ui::drag_image("##orbit", &tex, Vec2::new(ps, ps));
            if d.x != 0.0 || d.y != 0.0 {
                let s = &mut self.shader_graph_window;
                s.yaw += d.x * 0.5;
                s.pitch = (s.pitch + d.y * 0.5).clamp(-80.0, 80.0);
            }
        }
        let pn = self.shader_graph_window.preview_node;
        if pn >= 0 && self.shader_graph_window.graph.find(pn).is_some() {
            let title = {
                let e = self.engine.clone();
                let db = e.db().borrow();
                let g = &self.shader_graph_window.graph;
                node_title(g, g.find(pn).expect("node"), &db)
            };
            ui::separator_text(&format!("Node Preview: {title}"));
            let s2 = ps * 0.6;
            self.render_graph_preview(true, s2 as u32);
            if let Some(rt) = &self.shader_graph_window.node_rt {
                let tex = crate::host::view_texture(&rt.unorm_view);
                ui::image(&tex, Vec2::new(s2, s2), Vec2::default(), Vec2::new(1.0, 1.0));
            }
            ui::same_line();
            if ui::small_button("Close##np") {
                self.shader_graph_window.preview_node = -1;
            }
        }
    }
}

/// Entry points other modules call (Project window).
impl EditorApp {
    /// A new shader graph (`subgraph`, or a `target` "Lit" / "Unlit" graph with a Base Color property feeding the
    /// surface): the asset's path.
    pub fn create_shader_graph_asset(&mut self, folder: &str, subgraph: bool, target: &str) -> String {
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
        let _ = files::write_text_file(db.absolute_path(&path), &(crate::json_dump(&g.to_json(), 2) + "\n"));
        db.refresh();
        path
    }
}
