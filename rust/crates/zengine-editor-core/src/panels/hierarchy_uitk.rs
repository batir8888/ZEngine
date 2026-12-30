//! The Hierarchy window's content on UI Toolkit (C++ `HierarchyUITK.cpp`): a virtualised TreeView of the scene with
//! search, multi-selection synced with the editor, rename in place, drag & drop (reparent, prefabs, materials),
//! context menus, Scene view visibility / picking toggles and the prefab stage bar.

use std::cell::RefCell;
use std::hash::{Hash, Hasher};
use std::rc::{Rc, Weak};

use zengine_assets::prefab;
use zengine_core::{FastSet, ObjectId};
use zengine_engine::Engine;
use zengine_math::{Color, Vec2};
use zengine_ui::uitk::{
    Element, EventType, Handle, Label, Owned, Painter, PickingMode, Rect, SelectionType, TextField, TreeView,
    VisualElement, pseudo,
};

use crate::app::EditorApp;
use crate::form::{Form, Queue};
use crate::host::DragPayload;
use crate::panels::entities_window::{EcsRow, WorldRows, decode_row, entity_row, more_row, world_row};
use crate::{gui, icons, theme};

const HIERARCHY_USS: &str = r#"
.hier-toolbar { flex-direction: row; align-items: center; padding: 1px 3px; flex-shrink: 0; background-color: var(--bg-header); border-bottom-width: 1px; border-color: var(--line); }
.hier-search { flex-grow: 1; margin: 0 4px 0 0; }
.hier-add { min-height: 19px; width: 26px; padding: 0; margin: 0; background-color: rgba(0, 0, 0, 0); border-width: 0; }
.hier-add:hover { background-color: var(--bg-raised); }
.hier-tree { flex-grow: 1; }
.hier-empty { position: absolute; left: 8px; right: 8px; top: 40px; -unity-text-align: upper-center; color: var(--text-muted); white-space: normal; }
.hier-row { flex-direction: row; align-items: center; flex-grow: 1; }
.hier-name { flex-grow: 1; flex-shrink: 1; padding: 0 0 0 2px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.hier-row--inactive .hier-name { color: var(--text-muted); }
.hier-row--prefab .hier-name { color: var(--accent-strong); }
.hier-row--inactive.hier-row--prefab .hier-name { color: #5C7C9C; }
.hier-row--drop { background-color: rgba(76, 139, 245, 0.35); border-radius: 3px; }
.hier-toggle { width: 18px; height: 16px; flex-shrink: 0; opacity: 0; }
.hier-icon { width: 16px; height: 16px; flex-shrink: 0; margin-right: 3px; }
.hier-toggle--visible { opacity: 1; }
.hier-rename { position: absolute; }
.hier-row--ecs .hier-name { color: var(--accent-strong); }
.hier-row--world .hier-name { -unity-font-style: bold; }
.hier-row--more .hier-name { color: var(--text-muted); -unity-font-style: italic; }
"#;

/// Children of a Hierarchy row.
const ROW_ICON: usize = 0;
const ROW_NAME: usize = 1;
const ROW_EYE: usize = 2;
const ROW_PICK: usize = 3;

/// What the toolkit callbacks read (they run without the editor): mirrored from the editor every frame.
#[derive(Default)]
struct Shared {
    filter: String,
    /// The prefab stage's light (not listed) while a stage is open.
    stage_light: Option<ObjectId>,
    hidden: FastSet<ObjectId>,
    locked: FastSet<ObjectId>,
    hovered_row: u32,
    /// The selection the tree shows (row ids: scene objects and ECS rows).
    last_selection: Vec<u64>,
    /// The ECS worlds of Play mode and their listed entities (`EditorApp::entities_window`).
    ecs: Vec<WorldRows>,
}

#[derive(Default)]
pub struct State {
    /// The search text.
    pub filter: String,
    shared: Rc<RefCell<Shared>>,
    tree: Option<Handle<TreeView>>,
    search: Option<Handle<TextField>>,
    empty: Option<Handle<Label>>,
    stage_bar: Option<Element>,
    /// (structure version, scene path, filter, ECS rows) the rows were built for.
    built: Option<(u64, String, String, u64)>,
    /// ECS worlds the tree has shown this Play session (they open when they first appear).
    seen_worlds: FastSet<String>,
    /// What the visible rows showed when they were last bound.
    rows_sig: u64,
    pending_create: bool,
    pending_context: bool,
    context_object: ObjectId,
    rename_field: Option<Handle<TextField>>,
    renaming: ObjectId,
    drag_installed: bool,
    /// The panel form's queue (work of toolkit callbacks).
    queue: Queue<EditorApp>,
}

/// The row's id as the tree knows it (scene object or ECS row).
fn row_raw(row: Element) -> u64 {
    row.user_value("id").and_then(|v| v.as_u64()).unwrap_or(0)
}

/// The scene object of a row (0 for ECS rows).
fn row_id(row: Element) -> ObjectId {
    let id = row_raw(row);
    if decode_row(id).is_some() { 0 } else { id as ObjectId }
}

/// The Hierarchy row an element belongs to.
fn row_of(e: Option<Element>) -> Option<Element> {
    let mut cur = e;
    while let Some(x) = cur {
        if x.has_class("hier-row") {
            return Some(x);
        }
        cur = x.parent();
    }
    None
}

fn draw_eye(p: &mut Painter, r: Rect, hidden: bool, c: Color) {
    let (cx, cy) = (r.w * 0.5, r.h * 0.5);
    p.begin_path();
    p.arc_to(Vec2::new(cx, cy + 6.0), 8.5, 222.0, 318.0);
    p.arc_to(Vec2::new(cx, cy - 6.0), 8.5, 42.0, 138.0);
    p.close_path();
    p.stroke(c, 1.3);
    if !hidden {
        p.fill_rect(Rect::new(cx - 2.2, cy - 2.2, 4.4, 4.4), c, Some(&[2.2; 4]));
    } else {
        p.begin_path();
        p.move_to(Vec2::new(cx - 6.0, cy + 5.0));
        p.line_to(Vec2::new(cx + 6.0, cy - 5.0));
        p.stroke(c, 1.5);
    }
}

fn draw_pick(p: &mut Painter, r: Rect, locked: bool, c: Color) {
    let (x, y) = (r.w * 0.5 - 3.0, r.h * 0.5 - 6.0);
    p.begin_path();
    p.move_to(Vec2::new(x, y));
    p.line_to(Vec2::new(x, y + 11.0));
    p.line_to(Vec2::new(x + 8.0, y + 8.0));
    p.close_path();
    p.stroke(c, 1.3);
    if locked {
        p.begin_path();
        p.move_to(Vec2::new(x - 4.0, y + 12.0));
        p.line_to(Vec2::new(x + 10.0, y - 1.0));
        p.stroke(c, 1.5);
    }
}

fn toggle_color(hover: bool, set: bool) -> Color {
    if hover {
        Color::rgba(1.0, 1.0, 1.0, 1.0)
    } else if set {
        Color::rgba(0.9, 0.75, 0.43, 1.0)
    } else {
        Color::rgba(0.67, 0.67, 0.7, 0.85)
    }
}

/// The listed entities of a world, and a "more" row when the list is capped (or not read yet).
fn world_entities(w: &WorldRows) -> Vec<u64> {
    let mut rows: Vec<u64> = w.listed.iter().map(|e| entity_row(w.index, e.0, e.1)).collect();
    if w.total > w.listed.len() {
        rows.push(more_row(w.index));
    }
    rows
}

/// The text of an ECS row.
fn ecs_label(worlds: &[WorldRows], row: EcsRow) -> String {
    let world = |i: usize| worlds.iter().find(|w| w.index == i);
    match row {
        EcsRow::World(i) => world(i).map(|w| w.label()).unwrap_or_default(),
        EcsRow::More(i) => world(i).map(|w| format!("\u{2026} {} more", w.total - w.listed.len())).unwrap_or_default(),
        EcsRow::Entity { world: i, index, version } => world(i)
            .and_then(|w| w.entity_label(index, version))
            .map_or_else(|| format!("Entity({index})"), str::to_string),
    }
}

/// Whether one of the object's components (or scripts) has this type name: the "t:Type" search.
fn has_component_named(scene: &zengine_scene::Scene, id: ObjectId, name: &str) -> bool {
    let Some(g) = scene.get(id) else { return false };
    g.components().iter().any(|&c| {
        scene.component(c).is_some_and(|e| e.data.type_name().eq_ignore_ascii_case(name))
            || scene
                .get_as::<zengine_scene::components::ScriptComponent>(c)
                .is_some_and(|s| s.script_type.eq_ignore_ascii_case(name))
    })
}

/// The rows of the tree: roots (without the prefab stage's light) and the ECS worlds of Play mode, children, or a
/// flat list of search matches ("t:Type" matches component types).
fn tree_children(weak: &Weak<Engine>, shared: &RefCell<Shared>, parent: u64) -> Vec<u64> {
    if let Some(row) = decode_row(parent) {
        let sh = shared.borrow();
        return match row {
            EcsRow::World(i) => sh.ecs.iter().find(|w| w.index == i).map(world_entities).unwrap_or_default(),
            _ => Vec::new(),
        };
    }
    let Some(e) = weak.upgrade() else { return Vec::new() };
    let Ok(scene) = e.scene().try_borrow() else { return Vec::new() };
    let sh = shared.borrow();
    if !sh.filter.is_empty() {
        if parent != 0 {
            return Vec::new();
        }
        let f = sh.filter.to_ascii_lowercase();
        let ty = f.strip_prefix("t:").map(str::trim);
        let mut rows: Vec<u64> = scene
            .objects()
            .iter()
            .filter(|&&id| match ty {
                Some(t) => has_component_named(&scene, id, t),
                None => scene.get(id).is_some_and(|g| g.name.to_ascii_lowercase().contains(&f)),
            })
            .map(|&id| id as u64)
            .collect();
        // The entities were listed with the same search.
        for w in &sh.ecs {
            rows.extend(world_entities(w));
        }
        return rows;
    }
    if parent == 0 {
        let mut rows: Vec<u64> =
            scene.roots().iter().filter(|&&r| sh.stage_light != Some(r)).map(|&r| r as u64).collect();
        rows.extend(sh.ecs.iter().map(|w| world_row(w.index)));
        return rows;
    }
    let id = parent as ObjectId;
    if !scene.is_alive(id) {
        return Vec::new();
    }
    scene.transform(id).children().iter().map(|&c| c as u64).collect()
}

impl EditorApp {
    /// The window content (called inside the Hierarchy dock window).
    pub fn draw_uitk_hierarchy(&mut self) {
        self.toolkit_window("Hierarchy", |f, a| a.build_uitk_hierarchy(f), Some(HIERARCHY_USS), 0.0, 0.0);
        if !self.workspace.hierarchy_uitk.drag_installed
            && let Some(host) = self.uitk_windows.get_mut("Hierarchy").and_then(|w| w.host_mut())
        {
            self.workspace.hierarchy_uitk.drag_installed = true;
            let weak = Rc::downgrade(&self.engine);
            host.drag_source = Some(Box::new(move |pressed: Element| -> Option<DragPayload> {
                let row = row_of(Some(pressed))?;
                if pressed.has_class("hier-toggle") {
                    return None;
                }
                let id = row_id(row);
                let e = weak.upgrade()?;
                let scene = e.scene().try_borrow().ok()?;
                let name = scene.get(id)?.name.clone();
                Some(gui::Payload::object(id, &name))
            }));
        }

        // Menus: toolkit menus recorded from the shared menu code (it includes script-registered items).
        if std::mem::take(&mut self.workspace.hierarchy_uitk.pending_create) {
            self.open_menu(|a| a.draw_hierarchy_create_items(), None);
        }
        if std::mem::take(&mut self.workspace.hierarchy_uitk.pending_context) {
            let id = self.workspace.hierarchy_uitk.context_object;
            self.open_menu(
                move |a| {
                    if a.scene().is_alive(id) {
                        a.draw_hierarchy_context_items(id);
                    }
                },
                None,
            );
        }
        let typing = self.workspace.hierarchy_uitk.tree.and_then(|t| t.panel()).is_some_and(|p| p.wants_text_input());
        if gui::is_window_focused() && !typing {
            if gui::is_key_pressed(gui::function(2), false) && self.selected != 0 {
                self.renaming_object = self.selected;
                self.focus_rename = true;
            }
            if gui::is_key_pressed(gui::letter('F'), false) && self.selected != 0 {
                self.focus_selection();
            }
        }
    }

    fn build_uitk_hierarchy(&mut self, f: &mut Form<EditorApp>) {
        let q = f.queue();
        let weak = Rc::downgrade(&self.engine);
        let shared = self.workspace.hierarchy_uitk.shared.clone();
        self.workspace.hierarchy_uitk.queue = q.clone();

        f.begin_box("hier-toolbar");
        let search = f.add(TextField::new(""));
        search.set_name("search");
        search.add_class("hier-search");
        search.input().set_placeholder("Search...");
        {
            let q = q.clone();
            search.register_callback(EventType::Change, move |e| {
                if e.target == Some(search.el()) {
                    let v = search.value();
                    q.push(move |a: &mut EditorApp| a.workspace.hierarchy_uitk.filter = v);
                }
            });
        }
        let add = f.btn("+", |a| a.workspace.hierarchy_uitk.pending_create = true, "hier-add");
        add.set_tooltip("Create");
        f.end();
        let stage_bar = f.imgui(|a| a.draw_stage_bar(true));
        stage_bar.set_name("stagebar");

        let empty = f.add(Label::new(""));
        empty.set_name("empty");
        empty.add_class("hier-empty");
        empty.set_picking_mode(PickingMode::Ignore);
        empty.set_style("display", "none");
        let tree = f.add(TreeView::new());
        tree.set_name("tree");
        tree.add_class("hier-tree");
        tree.set_item_height(theme::row_height());
        tree.set_selection_type(SelectionType::Multiple);
        {
            let (weak, shared) = (weak.clone(), shared.clone());
            tree.set_children(move |parent| tree_children(&weak, &shared, parent));
        }
        {
            let weak = weak.clone();
            tree.set_parent_of(move |id| {
                match decode_row(id) {
                    Some(EcsRow::World(_)) => return 0,
                    Some(EcsRow::More(w) | EcsRow::Entity { world: w, .. }) => return world_row(w),
                    None => {}
                }
                let Some(e) = weak.upgrade() else { return 0 };
                let Ok(scene) = e.scene().try_borrow() else { return 0 };
                let id = id as ObjectId;
                if !scene.is_alive(id) {
                    return 0;
                }
                scene.transform(id).parent().map_or(0, |p| p as u64)
            });
        }
        {
            let (weak, shared, q) = (weak.clone(), shared.clone(), q.clone());
            tree.set_make_item(move || make_row(&weak, &shared, &q));
        }
        {
            let (weak, shared) = (weak.clone(), shared.clone());
            tree.set_bind_item(move |row, id, _| {
                row.set_user_value("id", id);
                let ecs = decode_row(id);
                row.enable_class("hier-row--ecs", ecs.is_some());
                row.enable_class("hier-row--world", matches!(ecs, Some(EcsRow::World(_))));
                row.enable_class("hier-row--more", matches!(ecs, Some(EcsRow::More(_))));
                if let Some(r) = ecs {
                    row.child_at(ROW_NAME).set_text(&ecs_label(&shared.borrow().ecs, r));
                    row.child_at(ROW_ICON).mark_dirty_repaint();
                    row.enable_class("hier-row--inactive", false);
                    row.enable_class("hier-row--prefab", false);
                    row.child_at(ROW_EYE).enable_class("hier-toggle--visible", false);
                    row.child_at(ROW_PICK).enable_class("hier-toggle--visible", false);
                    return;
                }
                let Some(e) = weak.upgrade() else { return };
                let Ok(scene) = e.scene().try_borrow() else { return };
                let id = id as ObjectId;
                let Some(g) = scene.get(id) else { return };
                row.child_at(ROW_NAME).set_text(&g.name);
                row.child_at(ROW_ICON).mark_dirty_repaint();
                row.enable_class("hier-row--inactive", !scene.active_in_hierarchy(id));
                row.enable_class("hier-row--prefab", prefab::is_instance(&scene, id));
                let sh = shared.borrow();
                let hovered = sh.hovered_row == row.handle();
                row.child_at(ROW_EYE).enable_class("hier-toggle--visible", hovered || sh.hidden.contains(&id));
                row.child_at(ROW_PICK).enable_class("hier-toggle--visible", hovered || sh.locked.contains(&id));
                row.child_at(ROW_EYE).mark_dirty_repaint();
            });
        }
        {
            let (shared, q) = (shared.clone(), q.clone());
            tree.set_on_selection_changed(move |ids| {
                // The most recently added id becomes the primary selection.
                let mut sh = shared.borrow_mut();
                let mut primary: u64 = 0;
                for &id in ids {
                    if !sh.last_selection.contains(&id) {
                        primary = id;
                    }
                }
                if primary == 0 && !ids.is_empty() {
                    primary = ids[0];
                }
                sh.last_selection = ids.to_vec();
                // An entity row selects the entity for the Inspector; world and "more" rows select nothing.
                let ecs = decode_row(primary);
                let extra: Vec<ObjectId> =
                    ids.iter().filter(|&&i| i != primary && decode_row(i).is_none()).map(|&i| i as ObjectId).collect();
                q.push(move |a: &mut EditorApp| match ecs {
                    Some(EcsRow::Entity { world, index, version }) => {
                        let e = a.entity_of_row(world, index, version);
                        a.select_entity(e);
                    }
                    Some(_) => {
                        a.select_entity(None);
                        a.selected = 0;
                        a.extra_selection.clear();
                    }
                    None => {
                        a.select_entity(None);
                        a.selected = primary as ObjectId;
                        a.selected_asset.clear();
                        a.extra_selection = extra;
                    }
                });
            });
        }
        {
            let q = q.clone();
            tree.set_on_items_chosen(move |_| q.push(|a: &mut EditorApp| a.focus_selection()));
        }
        {
            let (shared, q) = (shared.clone(), q.clone());
            tree.register_callback(EventType::ContextClick, move |e| match row_of(e.target) {
                Some(row) if decode_row(row_raw(row)).is_some() => {}
                Some(row) => {
                    let id = row_id(row);
                    let selected = shared.borrow().last_selection.contains(&(id as u64));
                    if !selected {
                        shared.borrow_mut().last_selection = vec![id as u64];
                        tree.set_selected_ids(&[id as u64], false);
                    }
                    q.push(move |a: &mut EditorApp| {
                        if !a.is_selected(id) {
                            a.select(id);
                        }
                        a.workspace.hierarchy_uitk.context_object = id;
                        a.workspace.hierarchy_uitk.pending_context = true;
                    });
                }
                None => q.push(|a: &mut EditorApp| a.workspace.hierarchy_uitk.pending_create = true),
            });
        }
        {
            // Empty area: a click clears the selection.
            let q = q.clone();
            tree.register_callback(EventType::PointerDown, move |e| {
                if row_of(e.target).is_none() && e.button == 0 {
                    q.push(|a: &mut EditorApp| {
                        a.selected = 0;
                        a.extra_selection.clear();
                    });
                }
            });
        }
        {
            // Drops on the empty area: unparent, instantiate at the root.
            let q = q.clone();
            tree.register_callback(EventType::DragPerform, move |e| {
                let v = e.new_value.clone();
                q.push(move |a: &mut EditorApp| drop_payload(a, None, &v));
            });
        }
        f.on_sync(|a| a.sync_uitk_hierarchy());
        self.workspace.hierarchy_uitk.tree = Some(tree);
        self.workspace.hierarchy_uitk.search = Some(search);
        self.workspace.hierarchy_uitk.empty = Some(empty);
        self.workspace.hierarchy_uitk.stage_bar = Some(stage_bar);
        self.workspace.hierarchy_uitk.built = None;
    }

    /// Per frame before the panel is drawn: mirrors the editor state for the callbacks, rebuilds or rebinds the
    /// rows, reflects the selection and starts renames.
    fn sync_uitk_hierarchy(&mut self) {
        self.sync_scene_visibility();
        let (Some(tree), Some(search), Some(empty), Some(stage_bar)) = (
            self.workspace.hierarchy_uitk.tree,
            self.workspace.hierarchy_uitk.search,
            self.workspace.hierarchy_uitk.empty,
            self.workspace.hierarchy_uitk.stage_bar,
        ) else {
            return;
        };
        self.sync_hierarchy_ecs(tree);
        if tree.list().kind().fixed_item_height.get() != theme::row_height() {
            tree.set_item_height(theme::row_height());
        }
        {
            let mut sh = self.workspace.hierarchy_uitk.shared.borrow_mut();
            sh.filter = self.workspace.hierarchy_uitk.filter.clone();
            sh.stage_light = self.stage.active.then_some(self.stage.light);
            if sh.hidden != self.scene_hidden {
                sh.hidden = self.scene_hidden.clone();
            }
            if sh.locked != self.scene_pick_locked {
                sh.locked = self.scene_pick_locked.clone();
            }
        }
        // The prefab stage bar only takes space while a prefab stage is open.
        if stage_bar.style().display_none == self.stage.active {
            stage_bar.set_style("display", if self.stage.active { "" } else { "none" });
        }
        if !search.has_focus() && !search.input().has_focus() && search.value() != self.workspace.hierarchy_uitk.filter
        {
            search.set_value(&self.workspace.hierarchy_uitk.filter, false);
        }

        // Rebuild when the scene structure or the search changes; rebind visible rows when what they show changed
        // (name, active state, prefab link, the Scene view flags, scrolling). Hover toggle visibility is updated
        // directly on the affected row in PointerEnter/PointerLeave without rebinding all visible rows.
        let (sv, ecs_hash, need_rebuild) = {
            let scene = self.scene();
            let mut h = std::collections::hash_map::DefaultHasher::new();
            self.workspace.hierarchy_uitk.shared.borrow().ecs.hash(&mut h);
            let ecs_h = h.finish();
            let sv = scene.structure_version();
            let same = self.workspace.hierarchy_uitk.built.as_ref().is_some_and(|b| {
                b.0 == sv && b.1 == scene.path && b.2 == self.workspace.hierarchy_uitk.filter && b.3 == ecs_h
            });
            (sv, ecs_h, !same)
        };
        if need_rebuild {
            let scene_path = self.scene().path.clone();
            self.workspace.hierarchy_uitk.built =
                Some((sv, scene_path, self.workspace.hierarchy_uitk.filter.clone(), ecs_hash));
            tree.rebuild();
            let none = tree_children(&Rc::downgrade(&self.engine), &self.workspace.hierarchy_uitk.shared, 0).is_empty();
            empty.set_text(if self.workspace.hierarchy_uitk.filter.is_empty() {
                "The scene is empty. Use + to create objects."
            } else {
                "No objects match the search"
            });
            empty.set_style("display", if none { "" } else { "none" });
            self.workspace.hierarchy_uitk.rows_sig = 0;
        } else {
            let lv = tree.list();
            let row_h = lv.kind().fixed_item_height.get().max(1.0);
            let sv = lv.scroll_view();
            let first = (sv.scroll_offset().y / row_h).floor().max(0.0) as usize;
            let count = (sv.viewport().layout().h / row_h).ceil() as usize + 1;
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (first, count).hash(&mut h);
            let scene = self.scene();
            tree.with_rows(|rows| {
                for r in rows.iter().skip(first).take(count) {
                    r.id.hash(&mut h);
                    if decode_row(r.id).is_some() {
                        continue;
                    }
                    let id = r.id as ObjectId;
                    if let Some(g) = scene.get(id) {
                        g.name.hash(&mut h);
                        (
                            scene.active_in_hierarchy(id),
                            prefab::is_instance(&scene, id),
                            self.scene_hidden.contains(&id),
                            self.scene_pick_locked.contains(&id),
                        )
                            .hash(&mut h);
                    }
                }
            });
            drop(scene);
            let sig = h.finish();
            if sig != self.workspace.hierarchy_uitk.rows_sig {
                self.workspace.hierarchy_uitk.rows_sig = sig;
                tree.refresh_items();
            }
        }

        // Selection made elsewhere (Scene view, scripts): reflect it, reveal and scroll to the primary object.
        let mut want: Vec<u64> = Vec::new();
        if self.selected != 0 {
            want.push(self.selected as u64);
        }
        want.extend(self.extra_selection.iter().map(|&i| i as u64));
        if let Some(e) = self.tools.entities_window.selected {
            want.push(entity_row(e.world, e.index, e.version));
        }
        let mut have = self.workspace.hierarchy_uitk.shared.borrow().last_selection.clone();
        want.sort_unstable();
        have.sort_unstable();
        if want != have {
            if self.selected != 0 {
                tree.expand_to(self.selected as u64);
            }
            tree.set_selected_ids(&want, false);
            if self.selected != 0 {
                tree.scroll_to_id(self.selected as u64);
            }
            self.workspace.hierarchy_uitk.shared.borrow_mut().last_selection = want;
        }
        let order_changed = tree.with_rows(|rows| {
            let mut n = 0usize;
            for r in rows {
                if decode_row(r.id).is_none() {
                    if self.hierarchy_order.get(n).copied() != Some(r.id as ObjectId) {
                        return true;
                    }
                    n += 1;
                }
            }
            n != self.hierarchy_order.len()
        });
        if order_changed {
            self.hierarchy_order_prev.clear();
            self.hierarchy_order_prev.extend_from_slice(&self.hierarchy_order);
            self.hierarchy_order.clear();
            tree.with_rows(|rows| {
                self.hierarchy_order
                    .extend(rows.iter().filter(|r| decode_row(r.id).is_none()).map(|r| r.id as ObjectId));
            });
            if self.hierarchy_order_prev.is_empty() {
                self.hierarchy_order_prev.extend_from_slice(&self.hierarchy_order);
            }
        }

        // Rename in place: a text field over the row (F2, context menu "Rename").
        if self.renaming_object != 0 && self.workspace.hierarchy_uitk.renaming != self.renaming_object {
            self.start_hierarchy_rename(tree);
        }
    }

    /// Play mode's ECS worlds: re-reads them (the entities of the open world nodes, or all matches of the search),
    /// opens worlds the first time they show, and drops the entity selection when an object or asset is selected.
    fn sync_hierarchy_ecs(&mut self, tree: Handle<TreeView>) {
        if self.tools.entities_window.selected.is_some() && (self.selected != 0 || !self.selected_asset.is_empty()) {
            self.select_entity(None);
        }
        if self.editing()
            && self.tools.entities_window.worlds.is_empty()
            && self.workspace.hierarchy_uitk.shared.borrow().ecs.is_empty()
        {
            return;
        }
        let filter = self.workspace.hierarchy_uitk.filter.trim().to_string();
        self.refresh_ecs_worlds(&filter, &|w| tree.is_expanded(world_row(w)), false);
        let mut opened = false;
        for w in &self.tools.entities_window.worlds {
            if self.workspace.hierarchy_uitk.seen_worlds.insert(w.name.clone()) {
                tree.set_expanded(world_row(w.index), true);
                opened = true;
            }
        }
        if opened {
            self.refresh_ecs_worlds(&filter, &|w| tree.is_expanded(world_row(w)), true);
        }
        if self.tools.entities_window.worlds.is_empty() {
            self.workspace.hierarchy_uitk.seen_worlds.clear();
        }
        let mut sh = self.workspace.hierarchy_uitk.shared.borrow_mut();
        if sh.ecs != self.tools.entities_window.worlds {
            sh.ecs = self.tools.entities_window.worlds.clone();
        }
    }

    fn start_hierarchy_rename(&mut self, tree: Handle<TreeView>) {
        if let Some(old) = self.workspace.hierarchy_uitk.rename_field.take() {
            old.remove();
        }
        let target = self.renaming_object;
        tree.expand_to(target as u64);
        tree.scroll_to_id(target as u64);
        let Some(panel) = tree.panel() else { return };
        panel.update(0.0);
        let mut row_el = None;
        tree.el().visit(&mut |v| {
            if v.has_class("hier-row") && row_id(v) == target && !v.style().display_none {
                row_el = Some(v);
            }
        });
        let name = self.scene().get(target).map(|g| g.name.clone());
        let (Some(row), Some(name)) = (row_el, name) else {
            self.renaming_object = 0;
            return;
        };
        let wb = row.child_at(ROW_NAME).world_bound();
        let field = TextField::new("");
        field.add_class("hier-rename");
        field.set_inline_style(&format!(
            "left: {}; top: {}; width: {}",
            crate::form::px(wb.x - 4.0),
            crate::form::px(wb.y - 2.0),
            crate::form::px((wb.w + 8.0).max(80.0))
        ));
        let raw = panel.overlay().hierarchy_add(field);
        raw.set_value(&name, false);
        let q = self.workspace.hierarchy_uitk.queue.clone();
        let done = Rc::new(std::cell::Cell::new(false));
        raw.input().set_on_commit(move || {
            if done.replace(true) {
                return;
            }
            let v = raw.value();
            q.push(move |a: &mut EditorApp| {
                if a.workspace.hierarchy_uitk.rename_field != Some(raw) {
                    return;
                }
                let current = a.scene().get(target).map(|g| g.name.clone());
                if current.is_some_and(|n| !v.is_empty() && v != n) {
                    if let Some(g) = a.scene_mut().get_mut(target) {
                        g.name = v;
                    }
                    a.mark_changed("Rename");
                }
                a.renaming_object = 0;
                a.workspace.hierarchy_uitk.renaming = 0;
                a.workspace.hierarchy_uitk.rename_field = None;
                raw.remove();
            });
        });
        raw.input().focus();
        raw.input().select_all();
        self.workspace.hierarchy_uitk.rename_field = Some(raw);
        self.workspace.hierarchy_uitk.renaming = target;
    }
}

/// A toolkit drop payload ({"type": "gameObject", "id"} / {"type": "asset", "path"}) onto a row (None: the empty
/// area).
fn drop_payload(a: &mut EditorApp, go: Option<ObjectId>, v: &zengine_core::Json) {
    match v.get("type").and_then(|t| t.as_str()) {
        Some("gameObject") => {
            let id = v.get("id").and_then(|i| i.as_u64()).unwrap_or(0);
            a.drop_on_hierarchy_object(go, "ZENGINE_GO", &id.to_string());
        }
        Some("asset") => {
            let p = v.get("path").and_then(|p| p.as_str()).unwrap_or("").to_string();
            a.drop_on_hierarchy_object(go, "ZENGINE_ASSET", &p);
        }
        _ => {}
    }
}

/// A recycled Hierarchy row: icon, name, eye (Scene view visibility), pick lock.
fn make_row(weak: &Weak<Engine>, shared: &Rc<RefCell<Shared>>, q: &Queue<EditorApp>) -> Owned {
    let row = VisualElement::new();
    row.add_class("hier-row");
    let r = row.el();
    let icon = row.add(VisualElement::new()).el();
    icon.add_class("hier-icon");
    row.add(Label::new("")).add_class("hier-name");
    let eye = row.add(VisualElement::new()).el();
    eye.add_class("hier-toggle");
    eye.set_name("eye");
    let pick = row.add(VisualElement::new()).el();
    pick.add_class("hier-toggle");
    pick.set_name("pick");
    {
        let weak = weak.clone();
        icon.set_generate_visual_content(move |p, rc| {
            match decode_row(row_raw(r)) {
                Some(EcsRow::World(_)) => return icons::draw(p, rc, icons::Id::Scene, icons::default_tint()),
                Some(EcsRow::Entity { .. }) => return icons::draw(p, rc, icons::Id::Component, icons::default_tint()),
                Some(EcsRow::More(_)) => return,
                None => {}
            }
            let Some(e) = weak.upgrade() else { return };
            let Ok(scene) = e.scene().try_borrow() else { return };
            let id = row_id(r);
            if scene.is_alive(id) {
                let a = if scene.active_in_hierarchy(id) { 1.0 } else { 0.45 };
                let t = icons::default_tint();
                icons::draw(p, rc, icons::for_game_object(&scene, id), Color::rgba(t.r, t.g, t.b, a));
            }
        });
    }
    {
        let shared = shared.clone();
        eye.set_generate_visual_content(move |p, rc| {
            let hidden = shared.borrow().hidden.contains(&row_id(r));
            draw_eye(p, rc, hidden, toggle_color(eye.pseudo_states() & pseudo::HOVER != 0, hidden));
        });
    }
    {
        let shared = shared.clone();
        pick.set_generate_visual_content(move |p, rc| {
            let locked = shared.borrow().locked.contains(&row_id(r));
            draw_pick(p, rc, locked, toggle_color(pick.pseudo_states() & pseudo::HOVER != 0, locked));
        });
    }
    eye.set_tooltip("Hide / show in the Scene view (Alt: only this object)");
    pick.set_tooltip("Disable / enable picking in the Scene view (Alt: only this object)");
    for (el, is_eye) in [(eye, true), (pick, false)] {
        let (q, shared) = (q.clone(), shared.clone());
        el.register_callback(EventType::PointerDown, move |e| {
            if e.button != 0 || decode_row(row_raw(r)).is_some() {
                return;
            }
            e.stop_propagation();
            let id = row_id(r);
            let alt = gui::io().key_alt;
            // Shown at once; the editor's sets follow when the queue runs.
            {
                let mut sh = shared.borrow_mut();
                let set = if is_eye { &mut sh.hidden } else { &mut sh.locked };
                if !set.remove(&id) {
                    set.insert(id);
                }
            }
            el.mark_dirty_repaint();
            q.push(move |a: &mut EditorApp| {
                if !a.scene().is_alive(id) {
                    return;
                }
                if is_eye {
                    let mut set = std::mem::take(&mut a.scene_hidden);
                    let on = !set.contains(&id);
                    a.set_scene_flag(&mut set, id, on, !alt);
                    a.scene_hidden = set;
                } else {
                    let mut set = std::mem::take(&mut a.scene_pick_locked);
                    let on = !set.contains(&id);
                    a.set_scene_flag(&mut set, id, on, !alt);
                    a.scene_pick_locked = set;
                }
                a.save_scene_visibility();
            });
        });
    }
    // The toggles show while the row is hovered (and always when set). Update only the affected row(s) directly
    // instead of triggering a full TreeView::refresh_items() on every hover change.
    fn update_row_hover_toggles(row: Element, hovered: bool, sh: &Shared) {
        if decode_row(row_raw(row)).is_some() {
            return;
        }
        let id = row_id(row);
        let eye = row.child_at(ROW_EYE);
        let pick = row.child_at(ROW_PICK);
        eye.enable_class("hier-toggle--visible", hovered || sh.hidden.contains(&id));
        pick.enable_class("hier-toggle--visible", hovered || sh.locked.contains(&id));
        eye.mark_dirty_repaint();
    }
    {
        let shared = shared.clone();
        row.register_callback(EventType::PointerEnter, move |_| {
            let prev = {
                let mut sh = shared.borrow_mut();
                let prev = sh.hovered_row;
                sh.hovered_row = r.handle();
                prev
            };
            let sh = shared.borrow();
            if prev != 0
                && prev != r.handle()
                && let Some(prev_el) = Element::from_handle(prev)
            {
                update_row_hover_toggles(prev_el, false, &sh);
            }
            update_row_hover_toggles(r, true, &sh);
        });
    }
    {
        let shared = shared.clone();
        row.register_callback(EventType::PointerLeave, move |_| {
            let cleared = {
                let mut sh = shared.borrow_mut();
                if sh.hovered_row == r.handle() {
                    sh.hovered_row = 0;
                    true
                } else {
                    false
                }
            };
            if cleared {
                update_row_hover_toggles(r, false, &shared.borrow());
            }
        });
    }
    row.register_callback(EventType::DragUpdated, move |_| {
        r.add_class("hier-row--drop");
        r.schedule(move || r.remove_class("hier-row--drop"), 120, 0);
    });
    {
        let q = q.clone();
        row.register_callback(EventType::DragPerform, move |e| {
            r.remove_class("hier-row--drop");
            let id = row_id(r);
            let v = e.new_value.clone();
            q.push(move |a: &mut EditorApp| {
                let go = a.scene().is_alive(id).then_some(id);
                if go.is_some() {
                    drop_payload(a, go, &v);
                }
            });
            e.stop_propagation();
        });
    }
    row.upcast()
}
