//! The Visual Effect Graph editor (FR-GFX-07): a `.vfx` asset as its four contexts side by side, as Unity's VFX
//! Graph stacks them: Spawn (rate, bursts, play and stop events), Initialize (capacity and blocks), Update (blocks)
//! and Output (blend, texture or mesh, space, sorting and blocks), with the exposed properties and the operators on
//! the left. A block setting (or an operator's input) is a value, one of the properties or an operator's result. Its
//! own undo stack; saved with 2-space indentation.
//!
//! Automation: "create-vfx", `"open-vfx:<path>"`, `"vfx-add:<Initialize|Update|Output>|<block>"`,
//! `"vfx-property:<name>|<Float|Vector3|Color|Bool>"`, `"vfx-operator:<type>"`,
//! `"vfx-bind:<Initialize|Update|Output>|<block index>|<setting>|<operator index>"`, "vfx-undo", "vfx-save".

use std::rc::Rc;

use zengine_core::{Json, files};
use zengine_math::Vec2;
use zengine_render::vfx::{
    VFX_BLENDS, VFX_BLOCKS, VFX_OPERATORS, VFX_VALUE_TYPES, VfxAsset, VfxBlock, VfxBurst, VfxContext, VfxOperator,
    VfxProperty, VfxValue, VfxValueType, block_type, operator_type,
};
use zengine_ui::uitk::StyleSheet;

use crate::timeline_uitk::{json_color_field, json_vector_field};
use zengine_editor_core::app::EditorApp;
use zengine_editor_core::form::Form;

pub use zengine_editor_core::panels::vfx_graph_window::State;

const CONTEXTS: [VfxContext; 3] = [VfxContext::Initialize, VfxContext::Update, VfxContext::Output];

fn context_name(c: VfxContext) -> &'static str {
    match c {
        VfxContext::Initialize => "Initialize",
        VfxContext::Update => "Update",
        VfxContext::Output => "Output",
    }
}

fn blocks_mut(a: &mut VfxAsset, c: VfxContext) -> &mut Vec<VfxBlock> {
    match c {
        VfxContext::Initialize => &mut a.initialize,
        VfxContext::Update => &mut a.update,
        VfxContext::Output => &mut a.output,
    }
}

fn blocks(a: &VfxAsset, c: VfxContext) -> &[VfxBlock] {
    match c {
        VfxContext::Initialize => &a.initialize,
        VfxContext::Update => &a.update,
        VfxContext::Output => &a.output,
    }
}

/// The graph of the window.
fn graph(a: &mut EditorApp) -> &mut VfxAsset {
    &mut a.graphs.vfx_graph_window.asset
}

/// Burst `i` of the spawn context.
fn burst(a: &mut EditorApp, i: usize) -> Option<&mut VfxBurst> {
    graph(a).bursts.get_mut(i)
}

/// The setting `name` of block `i` of context `c`.
fn operator_input<'a>(a: &'a mut EditorApp, i: usize, name: &str) -> Option<&'a mut VfxValue> {
    graph(a).operators.get_mut(i)?.inputs.get_mut(name)
}

/// The choices of a binding: "(value)", the properties, then the operators ("#i Type").
fn binding_options(g: &VfxAsset) -> Vec<String> {
    let mut options = vec!["(value)".to_string()];
    options.extend(g.properties.iter().map(|p| p.name.clone()));
    options.extend(g.operators.iter().enumerate().map(|(i, o)| format!("#{i} {}", o.op)));
    options
}

/// Every binding of the graph (rate, block settings, operator inputs).
fn for_each_value(g: &mut VfxAsset, f: &mut dyn FnMut(&mut VfxValue)) {
    f(&mut g.rate);
    for c in CONTEXTS {
        for b in blocks_mut(g, c) {
            b.settings.values_mut().for_each(&mut *f);
        }
    }
    for o in &mut g.operators {
        o.inputs.values_mut().for_each(&mut *f);
    }
}

/// Removes operator `i`: settings bound to it get a value, later operators move up.
fn remove_operator(g: &mut VfxAsset, i: usize) {
    if g.operators.try_remove(i).is_none() {
        return;
    }
    for_each_value(g, &mut |v| match v {
        VfxValue::Operator(k) if *k == i => *v = VfxValue::Literal([0.0; 4]),
        VfxValue::Operator(k) if *k > i => *k -= 1,
        _ => {}
    });
}

fn setting<'a>(a: &'a mut EditorApp, c: VfxContext, i: usize, name: &str) -> Option<&'a mut VfxValue> {
    blocks_mut(graph(a), c).get_mut(i)?.settings.get_mut(name)
}

pub(crate) trait VfxGraphExt {
    fn open_vfx_graph(&mut self, path: &str);
    fn save_vfx_graph(&mut self);
    fn vfx_commit(&mut self);
    fn vfx_undo(&mut self, redo: bool);
    fn create_vfx_asset(&mut self, folder: &str) -> String;
    fn draw_vfx_graph_window(&mut self);
    fn build_vfx_ui(&mut self, f: &mut Form<EditorApp>);
    fn build_vfx_columns(&mut self, b: &mut Form<EditorApp>);
    fn vfx_graph_test_command(&mut self, c: &str) -> bool;
}

impl VfxGraphExt for EditorApp {
    fn open_vfx_graph(&mut self, path: &str) {
        let asset = files::read_text_file(self.db().absolute_path(path))
            .ok()
            .and_then(|t| serde_json::from_str::<Json>(&t).ok())
            .and_then(|j| VfxAsset::from_json(&j));
        let Some(asset) = asset else {
            self.set_status(&format!("Not a visual effect graph: {path}"), 0);
            return;
        };
        if self.graphs.vfx_graph_window.dirty && self.graphs.vfx_graph_window.path != path {
            self.save_vfx_graph();
        }
        let last_state = asset.to_json();
        self.graphs.vfx_graph_window =
            State { open: true, path: path.to_string(), asset, last_state, ..Default::default() };
        self.pending_focus_window = "Visual Effect Graph".into();
    }

    fn save_vfx_graph(&mut self) {
        let s = &self.graphs.vfx_graph_window;
        if s.path.is_empty() {
            return;
        }
        let text = zengine_editor_core::json_dump(&s.asset.to_json(), 2) + "\n";
        let file = self.db().absolute_path(&s.path);
        if files::write_text_file(file, &text).is_ok() {
            self.graphs.vfx_graph_window.dirty = false;
            self.db().refresh();
        } else {
            let p = s.path.clone();
            self.set_status(&format!("Could not save {p}"), 0);
        }
    }

    /// One undo step for the change just made (capped to bound JSON undo history memory).
    fn vfx_commit(&mut self) {
        const MAX_VFX_UNDO: usize = 64;
        let s = &mut self.graphs.vfx_graph_window;
        let now = s.asset.to_json();
        if now == s.last_state {
            return;
        }
        if s.undo.len() >= MAX_VFX_UNDO {
            s.undo.remove(0);
        }
        s.undo.push(std::mem::replace(&mut s.last_state, now));
        s.redo.clear();
        s.dirty = true;
    }

    fn vfx_undo(&mut self, redo: bool) {
        let s = &mut self.graphs.vfx_graph_window;
        let (from, to) = if redo { (&mut s.redo, &mut s.undo) } else { (&mut s.undo, &mut s.redo) };
        let Some(prev) = from.pop() else { return };
        to.push(s.asset.to_json());
        if let Some(a) = VfxAsset::from_json(&prev) {
            s.asset = a;
        }
        s.last_state = s.asset.to_json();
        s.dirty = true;
    }

    /// A new graph in `folder` (a fountain of sparks); its path.
    fn create_vfx_asset(&mut self, folder: &str) -> String {
        let mut db = self.db();
        let path = db.unique_path(folder, "NewVisualEffect", ".vfx");
        let _ = files::write_text_file(
            db.absolute_path(&path),
            &(zengine_editor_core::json_dump(&VfxAsset::default().to_json(), 2) + "\n"),
        );
        db.refresh();
        path
    }

    fn draw_vfx_graph_window(&mut self) {
        self.dock_window(
            "Visual Effect Graph",
            Vec2::new(1100.0, 640.0),
            |a| &mut a.graphs.vfx_graph_window.open,
            |app| app.toolkit_window("Visual Effect Graph", |f, a| a.build_vfx_ui(f), None, 0.0, 0.0),
        );
        // Closing keeps the work.
        if !self.graphs.vfx_graph_window.open && self.graphs.vfx_graph_window.dirty {
            self.save_vfx_graph();
        }
    }

    fn build_vfx_ui(&mut self, f: &mut Form<EditorApp>) {
        VFX_SHEET.with(|s| f.root().add_style_sheet(s.clone()));
        f.begin_box("vfx-bar");
        f.dyn_text(
            |a| {
                format!("{}{}", a.graphs.vfx_graph_window.path, if a.graphs.vfx_graph_window.dirty { " *" } else { "" })
            },
            "vfx-path",
        );
        f.btn("Save", |a| a.save_vfx_graph(), "");
        let undo = f.btn("Undo", |a| a.vfx_undo(false), "");
        f.enable_if(undo, |a| !a.graphs.vfx_graph_window.undo.is_empty());
        let redo = f.btn("Redo", |a| a.vfx_undo(true), "");
        f.enable_if(redo, |a| !a.graphs.vfx_graph_window.redo.is_empty());
        f.end();
        f.begin_row("vfx-row");
        // Structure changes (blocks, bindings, properties, bursts) rebuild the columns; values are synced in place.
        let key = |a: &mut EditorApp| {
            let g = &a.graphs.vfx_graph_window.asset;
            let bound = |n: &str, v: &VfxValue| match v {
                VfxValue::Property(p) => format!("{n}={p};"),
                VfxValue::Operator(i) => format!("{n}=#{i};"),
                VfxValue::Literal(_) => String::new(),
            };
            let mut k = format!("{}|{}|{}|", g.bursts.len(), bound("rate", &g.rate), g.mesh.is_empty());
            k.extend(g.properties.iter().map(|p| format!("{}:{:?};", p.name, p.value_type)));
            for o in &g.operators {
                k += &format!("|{}:{:?}:", o.op, o.value_type);
                k.extend(o.inputs.iter().map(|(n, v)| bound(n, v)));
            }
            for c in CONTEXTS {
                k += "|";
                for b in blocks(g, c) {
                    k += &format!("{}{},", b.block_type, b.enabled);
                    k.extend(b.settings.iter().map(|(n, v)| bound(n, v)));
                }
            }
            k
        };
        f.rebuilding(key, |b, a| a.build_vfx_columns(b), "vfx-row");
        f.end();
    }

    fn build_vfx_columns(&mut self, b: &mut Form<EditorApp>) {
        let g = self.graphs.vfx_graph_window.asset.clone();
        // ---- blackboard
        b.begin_scroll("vfx-col");
        b.text("Properties", "vfx-title");
        for (i, p) in g.properties.iter().enumerate() {
            b.begin_section(&format!("{}  ({})", p.name, p.value_type.name()), false);
            b.text_in(
                "Name",
                move |a| graph(a).properties.get(i).map(|p| p.name.clone()).unwrap_or_default(),
                move |a, v| {
                    if v.is_empty() {
                        return;
                    }
                    rename_property(graph(a), i, &v);
                    a.vfx_commit();
                },
                true,
            );
            b.choice(
                "Type",
                |_| VFX_VALUE_TYPES.map(String::from).to_vec(),
                move |a| graph(a).properties.get(i).map_or(0, |p| p.value_type as i32),
                move |a, t| {
                    if let Some(p) = graph(a).properties.get_mut(i) {
                        p.value_type = VfxValueType::from_name(VFX_VALUE_TYPES[t.clamp(0, 3) as usize]);
                    }
                    a.vfx_commit();
                },
            );
            value_field(
                b,
                "Value",
                p.value_type,
                move |a| graph(a).properties.get(i).map_or([0.0; 4], |p| p.value),
                move |a, v| {
                    if let Some(p) = graph(a).properties.get_mut(i) {
                        p.value = v;
                    }
                    a.vfx_commit();
                },
            );
            b.btn(
                "Remove",
                move |a| {
                    if graph(a).properties.try_remove(i).is_some() {
                        a.vfx_commit();
                    }
                },
                "",
            );
            b.end();
        }
        b.btn(
            "+ Property",
            |a| {
                let n = graph(a).properties.len();
                graph(a).properties.push(VfxProperty {
                    name: format!("Property{n}"),
                    value_type: VfxValueType::Float,
                    value: [1.0, 0.0, 0.0, 0.0],
                });
                a.vfx_commit();
            },
            "",
        );

        // Operators: computations a setting can be bound to.
        b.text("Operators", "vfx-title");
        let options = binding_options(&g);
        for (i, o) in g.operators.iter().enumerate() {
            b.begin_section(&format!("#{i} {}", o.op), true);
            b.choice(
                "Type",
                |_| VFX_VALUE_TYPES[..3].iter().map(|s| s.to_string()).collect(),
                move |a| graph(a).operators.get(i).map_or(0, |o| o.value_type as i32),
                move |a, t| {
                    if let Some(o) = graph(a).operators.get_mut(i) {
                        o.value_type = VfxValueType::from_name(VFX_VALUE_TYPES[t.clamp(0, 2) as usize]);
                    }
                    a.vfx_commit();
                },
            );
            if let Some(t) = operator_type(&o.op) {
                for (name, ty, _) in t.inputs {
                    let name: &'static str = name;
                    let current = o.inputs.get(name).cloned().unwrap_or(VfxValue::Literal([0.0; 4]));
                    binding_field(
                        b,
                        name,
                        ty.unwrap_or(o.value_type),
                        &options,
                        &current,
                        move |a| operator_input(a, i, name),
                        |a| a.vfx_commit(),
                    );
                }
            }
            b.btn(
                "Remove",
                move |a| {
                    remove_operator(graph(a), i);
                    a.vfx_commit();
                },
                "",
            );
            b.end();
        }
        let ops: Vec<String> = VFX_OPERATORS.iter().map(|o| o.name.to_string()).collect();
        let ops = Rc::new(ops);
        let ops2 = ops.clone();
        b.choice(
            "+ Operator",
            move |_| (*ops).clone(),
            |_| -1,
            move |a, i| {
                if let Some(n) = ops2.get(i.max(0) as usize) {
                    graph(a).operators.push(VfxOperator::new(n));
                    a.vfx_commit();
                }
            },
        );
        b.end();

        // ---- spawn
        b.begin_scroll("vfx-col");
        b.text("Spawn", "vfx-title");
        let props = binding_options(&g);
        binding_field(
            b,
            "Rate (per second)",
            VfxValueType::Float,
            &props,
            &g.rate,
            |a| Some(&mut graph(a).rate),
            |a| a.vfx_commit(),
        );
        b.text_in(
            "Play Event",
            |a| graph(a).play_event.clone(),
            |a, v| {
                graph(a).play_event = v;
                a.vfx_commit();
            },
            true,
        );
        b.text_in(
            "Stop Event",
            |a| graph(a).stop_event.clone(),
            |a, v| {
                graph(a).stop_event = v;
                a.vfx_commit();
            },
            true,
        );
        b.text("Bursts", "vfx-subtitle");
        for i in 0..g.bursts.len() {
            b.begin_box("vfx-block");
            b.number(
                "Count",
                true,
                move |a| burst(a, i).map_or(0.0, |x| x.count as f64),
                move |a, v| {
                    if let Some(x) = burst(a, i) {
                        x.count = v.max(0.0) as f32;
                    }
                    a.vfx_commit();
                },
            );
            b.number(
                "Time",
                false,
                move |a| burst(a, i).map_or(0.0, |x| x.time as f64),
                move |a, v| {
                    if let Some(x) = burst(a, i) {
                        x.time = v.max(0.0) as f32;
                    }
                    a.vfx_commit();
                },
            );
            b.text_in(
                "On Event",
                move |a| burst(a, i).map(|x| x.event.clone()).unwrap_or_default(),
                move |a, v| {
                    if let Some(x) = burst(a, i) {
                        x.event = v;
                    }
                    a.vfx_commit();
                },
                true,
            );
            b.btn(
                "Remove",
                move |a| {
                    if graph(a).bursts.try_remove(i).is_some() {
                        a.vfx_commit();
                    }
                },
                "",
            );
            b.end();
        }
        b.btn(
            "+ Burst",
            |a| {
                graph(a).bursts.push(VfxBurst { time: 0.0, count: 100.0, event: String::new() });
                a.vfx_commit();
            },
            "",
        );
        b.end();

        // ---- initialize, update, output
        for c in CONTEXTS {
            b.begin_scroll("vfx-col");
            b.text(context_name(c), "vfx-title");
            match c {
                VfxContext::Initialize => {
                    b.number(
                        "Capacity",
                        true,
                        |a| graph(a).capacity as f64,
                        |a, v| {
                            graph(a).capacity = (v.max(1.0) as u32).min(zengine_render::vfx::MAX_VFX_CAPACITY);
                            a.vfx_commit();
                        },
                    );
                }
                VfxContext::Output => {
                    b.choice(
                        "Blend",
                        |_| VFX_BLENDS.map(String::from).to_vec(),
                        |a| graph(a).blend,
                        |a, i| {
                            graph(a).blend = i.clamp(0, 2);
                            a.vfx_commit();
                        },
                    );
                    b.text_in(
                        "Mesh",
                        |a| {
                            let m = graph(a).mesh.clone();
                            if m.starts_with("builtin:") { m } else { a.db().path_from_ref(&m) }
                        },
                        |a, v| {
                            let r =
                                if v.is_empty() || v.starts_with("builtin:") { v } else { a.db().ref_from_path(&v) };
                            graph(a).mesh = r;
                            a.vfx_commit();
                        },
                        true,
                    );
                    b.bool(
                        "Sort",
                        |a| graph(a).sort,
                        |a, v| {
                            graph(a).sort = v;
                            a.vfx_commit();
                        },
                    );
                    b.text_in(
                        "Texture",
                        |a| {
                            let t = graph(a).texture.clone();
                            a.db().path_from_ref(&t)
                        },
                        |a, v| {
                            let r = if v.is_empty() { String::new() } else { a.db().ref_from_path(&v) };
                            graph(a).texture = r;
                            a.vfx_commit();
                        },
                        true,
                    );
                    b.bool(
                        "World Space",
                        |a| graph(a).world_space,
                        |a, v| {
                            graph(a).world_space = v;
                            a.vfx_commit();
                        },
                    );
                }
                VfxContext::Update => {
                    b.note("Age and death of the particles, then the blocks, then position += velocity");
                }
            }
            for (i, block) in blocks(&g, c).iter().enumerate() {
                b.begin_box("vfx-block");
                b.begin_row("vfx-block-head");
                b.bool(
                    "",
                    move |a| blocks_mut(graph(a), c).get(i).is_some_and(|x| x.enabled),
                    move |a, v| {
                        if let Some(x) = blocks_mut(graph(a), c).get_mut(i) {
                            x.enabled = v;
                        }
                        a.vfx_commit();
                    },
                );
                b.text(&block.block_type, "vfx-block-title");
                b.btn(
                    "x",
                    move |a| {
                        if blocks_mut(graph(a), c).try_remove(i).is_some() {
                            a.vfx_commit();
                        }
                    },
                    "",
                );
                b.end();
                let Some(t) = block_type(&block.block_type) else {
                    b.note("Unknown block");
                    b.end();
                    continue;
                };
                for (name, ty, _) in t.settings {
                    let name: &'static str = name;
                    let current = block.settings.get(name).cloned().unwrap_or(VfxValue::Literal([0.0; 4]));
                    binding_field(b, name, *ty, &props, &current, move |a| setting(a, c, i, name), |a| a.vfx_commit());
                }
                b.end();
            }
            let names: Vec<String> = VFX_BLOCKS.iter().filter(|t| t.context == c).map(|t| t.name.to_string()).collect();
            let list = Rc::new(names);
            let l2 = list.clone();
            b.choice(
                "+ Block",
                move |_| (*list).clone(),
                |_| -1,
                move |a, i| {
                    if let Some(n) = l2.get(i.max(0) as usize) {
                        blocks_mut(graph(a), c).push(VfxBlock::new(n));
                        a.vfx_commit();
                    }
                },
            );
            b.end();
        }
    }

    fn vfx_graph_test_command(&mut self, c: &str) -> bool {
        if c == "create-vfx" {
            let folder = self.current_folder.clone();
            self.selected_asset = self.create_vfx_asset(&folder);
            return true;
        }
        let open = self.graphs.vfx_graph_window.open;
        if let Some(a) = c.strip_prefix("vfx-add:")
            && open
        {
            let (ctx, block) = a.split_once('|').unwrap_or((a, ""));
            if let Some(cx) = CONTEXTS.into_iter().find(|x| context_name(*x) == ctx)
                && block_type(block).is_some_and(|t| t.context == cx)
            {
                blocks_mut(graph(self), cx).push(VfxBlock::new(block));
                self.vfx_commit();
            }
            return true;
        }
        if let Some(a) = c.strip_prefix("vfx-property:")
            && open
        {
            let (name, ty) = a.split_once('|').unwrap_or((a, "Float"));
            graph(self).properties.push(VfxProperty {
                name: name.to_owned(),
                value_type: VfxValueType::from_name(ty),
                value: [0.0; 4],
            });
            self.vfx_commit();
            return true;
        }
        if let Some(t) = c.strip_prefix("vfx-operator:")
            && open
        {
            if operator_type(t).is_some() {
                graph(self).operators.push(VfxOperator::new(t));
                self.vfx_commit();
            }
            return true;
        }
        if let Some(a) = c.strip_prefix("vfx-bind:")
            && open
        {
            let parts: Vec<&str> = a.split('|').collect();
            if let [ctx, block, name, op] = parts[..]
                && let Some(cx) = CONTEXTS.into_iter().find(|x| context_name(*x) == ctx)
                && let (Ok(bi), Ok(oi)) = (block.parse::<usize>(), op.parse::<usize>())
                && let Some(v) = setting(self, cx, bi, name)
            {
                *v = VfxValue::Operator(oi);
                self.vfx_commit();
            }
            return true;
        }
        if c == "vfx-undo" && open {
            self.vfx_undo(false);
            return true;
        }
        if c == "vfx-save" && open {
            self.save_vfx_graph();
            return true;
        }
        false
    }
}

/// Renames property `i` and the settings bound to it.
fn rename_property(g: &mut VfxAsset, i: usize, name: &str) {
    let Some(old) = g.properties.get(i).map(|p| p.name.clone()) else { return };
    g.properties[i].name = name.to_owned();
    let rebind = |v: &mut VfxValue| {
        if matches!(v, VfxValue::Property(p) if *p == old) {
            *v = VfxValue::Property(name.to_owned());
        }
    };
    for_each_value(g, &mut |v| rebind(v));
}

/// A field for a value of type `ty` (float, vector3, colour, bool).
fn value_field(
    b: &mut Form<EditorApp>,
    label: &str,
    ty: VfxValueType,
    get: impl Fn(&mut EditorApp) -> [f32; 4] + 'static,
    set: impl Fn(&mut EditorApp, [f32; 4]) + 'static,
) {
    match ty {
        VfxValueType::Float => {
            let set = Rc::new(set);
            b.number(label, false, move |a| get(a)[0] as f64, move |a, v| set(a, [v as f32, 0.0, 0.0, 0.0]));
        }
        VfxValueType::Vector3 => {
            json_vector_field(b, label, 3, get, set);
        }
        VfxValueType::Color => {
            json_color_field(b, label, get, set, true);
        }
        VfxValueType::Bool => {
            b.bool(label, move |a| get(a)[0] > 0.5, move |a, v| set(a, [if v { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0]));
        }
    }
}

/// A block setting (or the spawn rate): a choice of value or property, then the value's field when not bound.
fn binding_field(
    b: &mut Form<EditorApp>,
    label: &str,
    ty: VfxValueType,
    props: &[String],
    current: &VfxValue,
    at: impl Fn(&mut EditorApp) -> Option<&mut VfxValue> + Clone + 'static,
    commit: impl Fn(&mut EditorApp) + Clone + 'static,
) {
    // `props`: the choices of [`binding_options`] ("(value)", properties, operators).
    let opts = props.to_vec();
    let (at1, at2, at3) = (at.clone(), at.clone(), at);
    let (c1, c2) = (commit.clone(), commit);
    b.choice_static(
        label,
        props.to_vec(),
        move |a| {
            let props = graph(a).properties.len();
            match at1(a) {
                Some(VfxValue::Property(p)) => opts.iter().position(|o| o == p).map_or(0, |i| i as i32),
                Some(VfxValue::Operator(k)) => (1 + props + *k) as i32,
                _ => 0,
            }
        },
        move |a, i| {
            let props: Vec<String> = graph(a).properties.iter().map(|p| p.name.clone()).collect();
            let operators = graph(a).operators.len();
            if let Some(v) = at2(a) {
                let i = i.max(0) as usize;
                *v = match i {
                    i if i >= 1 && i <= props.len() => VfxValue::Property(props[i - 1].clone()),
                    i if i > props.len() && i <= props.len() + operators => VfxValue::Operator(i - 1 - props.len()),
                    _ => VfxValue::Literal(match v {
                        VfxValue::Literal(x) => *x,
                        _ => [0.0; 4],
                    }),
                };
            }
            c1(a);
        },
    );
    if matches!(current, VfxValue::Literal(_)) {
        let at4 = at3.clone();
        value_field(
            b,
            "",
            ty,
            move |a| match at3(a) {
                Some(VfxValue::Literal(x)) => *x,
                _ => [0.0; 4],
            },
            move |a, v| {
                if let Some(x) = at4(a) {
                    *x = VfxValue::Literal(v);
                }
                c2(a);
            },
        );
    }
}

const VFX_USS: &str = r#"
.vfx-bar { flex-direction: row; align-items: center; flex-shrink: 0; padding: 2px 4px; background-color: var(--bg-header); }
.vfx-bar .unity-button { min-height: 18px; margin: 0 2px; padding: 0 8px; flex-shrink: 0; }
.vfx-path { color: var(--text-label); padding: 0 8px 0 2px; flex-shrink: 1; white-space: nowrap; overflow: hidden; }
.vfx-row { flex-direction: row; flex-grow: 1; }
.vfx-col { flex-grow: 1; flex-basis: 0; min-width: 170px; margin: 2px; background-color: var(--bg-chrome); border-width: 1px; border-color: var(--line); }
.vfx-col .unity-base-field__label { width: 70px; min-width: 40px; }
.vfx-title { -unity-font-style: bold; padding: 6px 4px 2px 4px; color: var(--text); border-bottom-width: 1px; border-color: var(--line-strong); margin-bottom: 3px; }
.vfx-subtitle { -unity-font-style: bold; padding: 4px 4px 2px 4px; color: var(--text-label); }
.vfx-block { margin: 3px 2px; padding: 2px; background-color: var(--bg-popup); border-width: 1px; border-color: var(--line); border-radius: 3px; }
.vfx-block-head { flex-direction: row; align-items: center; }
.vfx-block-title { flex-grow: 1; -unity-font-style: bold; color: var(--text-strong); }
"#;

thread_local! {
    static VFX_SHEET: Rc<StyleSheet> = StyleSheet::parse(VFX_USS, "builtin:vfxgraph.uss");
}

pub fn open_vfx_graph(app: &mut EditorApp, path: &str) {
    <EditorApp as VfxGraphExt>::open_vfx_graph(app, path);
}
pub fn save_vfx_graph(app: &mut EditorApp) {
    <EditorApp as VfxGraphExt>::save_vfx_graph(app);
}
pub fn vfx_commit(app: &mut EditorApp) {
    <EditorApp as VfxGraphExt>::vfx_commit(app);
}
pub fn vfx_undo(app: &mut EditorApp, redo: bool) {
    <EditorApp as VfxGraphExt>::vfx_undo(app, redo);
}
pub fn create_vfx_asset(app: &mut EditorApp, folder: &str) -> String {
    <EditorApp as VfxGraphExt>::create_vfx_asset(app, folder)
}
pub fn draw_vfx_graph_window(app: &mut EditorApp) {
    <EditorApp as VfxGraphExt>::draw_vfx_graph_window(app);
}
pub fn vfx_graph_test_command(app: &mut EditorApp, c: &str) -> bool {
    <EditorApp as VfxGraphExt>::vfx_graph_test_command(app, c)
}
