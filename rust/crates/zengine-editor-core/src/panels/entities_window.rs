//! ECS in the editor, after Unity 6.6's Entities integration: in Play mode the Hierarchy lists the ECS worlds with
//! their entities that are not GameObjects (`hierarchy_uitk` draws the rows from [`State::worlds`]), the Inspector
//! shows the selected entity's components, and the Systems window shows each world's system groups and systems in
//! update order with their entity counts, last update time, UpdateBefore/UpdateAfter relationships and queries.
//!
//! The data comes from the managed JSON commands `entitiesWorlds`, `entitiesList`, `entitiesInspect`,
//! `entitiesSystems` and `entitiesSetSystemEnabled` (`managed/ZEngine/Entities/EntitiesDebug.cs`), polled a few
//! times a second while the editor plays.
//!
//! Automation: "window:Systems".

use serde_json::json;
use zengine_core::Json;
use zengine_engine::PlayState;
use zengine_math::Vec2;
use zengine_ui::uitk::EventType;

use crate::app::EditorApp;
use crate::form::Form;
use crate::gui;

/// At most this many entities of a world are listed in the Hierarchy (a "… N more" row follows).
pub const HIERARCHY_LIMIT: usize = 1000;

// Hierarchy row ids of the ECS rows (scene object ids are u32, so the high bits are free): world nodes, "more"
// rows and entities (world in bits 56..60, the low 24 bits of the version in 32..55, the index in 0..31).
pub const ECS_ROW: u64 = 1 << 63;
const WORLD_ROW: u64 = 1 << 62;
const MORE_ROW: u64 = 1 << 61;

/// What an ECS row of the Hierarchy stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EcsRow {
    World(usize),
    More(usize),
    Entity { world: usize, index: u32, version: u32 },
}

pub fn world_row(world: usize) -> u64 {
    ECS_ROW | WORLD_ROW | world as u64
}
pub fn more_row(world: usize) -> u64 {
    ECS_ROW | MORE_ROW | world as u64
}
pub fn entity_row(world: usize, index: u32, version: u32) -> u64 {
    ECS_ROW | ((world as u64 & 0x1F) << 56) | ((version as u64 & 0xFF_FFFF) << 32) | index as u64
}
pub fn decode_row(id: u64) -> Option<EcsRow> {
    if id & ECS_ROW == 0 {
        return None;
    }
    Some(if id & WORLD_ROW != 0 {
        EcsRow::World((id & 0xFFFF) as usize)
    } else if id & MORE_ROW != 0 {
        EcsRow::More((id & 0xFFFF) as usize)
    } else {
        EcsRow::Entity {
            world: ((id >> 56) & 0x1F) as usize,
            index: id as u32,
            version: ((id >> 32) & 0xFF_FFFF) as u32,
        }
    })
}

/// An entity of a world (its world index in `World.All`, index and version).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EntityRef {
    pub world: usize,
    pub index: u32,
    pub version: u32,
}

/// A world as the Hierarchy lists it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct WorldRows {
    pub index: usize,
    pub name: String,
    pub entities: usize,
    pub game_objects: usize,
    /// Entities that are not GameObjects (matching the Hierarchy search), in index order: (index, version, label).
    pub listed: Vec<(u32, u32, String)>,
    /// How many match in all (`listed` holds the first [`HIERARCHY_LIMIT`]).
    pub total: usize,
}

impl WorldRows {
    pub fn label(&self) -> String {
        format!("World: {} ({} entities)", self.name, self.entities)
    }
    pub fn entity_label(&self, index: u32, version: u32) -> Option<&str> {
        self.listed.iter().find(|e| e.0 == index && e.1 & 0xFF_FFFF == version).map(|e| e.2.as_str())
    }
}

/// A system of the Systems window's tree, flattened in update order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SystemRow {
    pub name: String,
    pub type_name: String,
    pub depth: usize,
    pub group: bool,
    pub enabled: bool,
    pub running: bool,
    pub ms: f64,
    pub entities: i64,
    pub before: Vec<String>,
    pub after: Vec<String>,
    /// (description, matching entities).
    pub queries: Vec<(String, i64)>,
}

impl SystemRow {
    /// The Scheduling column: the systems this one updates before (↑) and after (↓).
    pub fn scheduling(&self) -> String {
        let mut parts = Vec::new();
        if !self.before.is_empty() {
            parts.push(format!("before {}", self.before.join(", ")));
        }
        if !self.after.is_empty() {
            parts.push(format!("after {}", self.after.join(", ")));
        }
        parts.join("; ")
    }
}

pub struct State {
    /// The worlds of Play mode for the Hierarchy (empty in Edit mode).
    pub worlds: Vec<WorldRows>,
    worlds_time: f64,
    /// The entity the Inspector shows (selected in the Hierarchy).
    pub selected: Option<EntityRef>,
    /// `entitiesInspect` of the selected entity.
    pub inspect: Json,
    inspect_time: f64,
    /// The Systems window: the world shown, its systems, the selected system (type name) and the name filter.
    pub systems_world: usize,
    pub systems: Vec<SystemRow>,
    systems_time: f64,
    pub selected_system: String,
    pub systems_filter: String,
}

impl Default for State {
    fn default() -> Self {
        Self {
            worlds: Vec::new(),
            worlds_time: -1.0,
            selected: None,
            inspect: Json::Null,
            inspect_time: -1.0,
            systems_world: 0,
            systems: Vec::new(),
            systems_time: -1.0,
            selected_system: String::new(),
            systems_filter: String::new(),
        }
    }
}

const REFRESH: f64 = 0.5;

fn num(j: &Json, k: &str) -> i64 {
    j.get(k).and_then(Json::as_i64).unwrap_or(0)
}
fn text(j: &Json, k: &str) -> String {
    j.get(k).and_then(Json::as_str).unwrap_or("").to_string()
}
fn strings(j: &Json, k: &str) -> Vec<String> {
    j.get(k).and_then(Json::as_array).into_iter().flatten().filter_map(|s| s.as_str().map(str::to_string)).collect()
}

fn flatten(list: &Json, depth: usize, out: &mut Vec<SystemRow>) {
    for s in list.as_array().into_iter().flatten() {
        out.push(SystemRow {
            name: text(s, "name"),
            type_name: text(s, "type"),
            depth,
            group: s.get("group").and_then(Json::as_bool).unwrap_or(false),
            enabled: s.get("enabled").and_then(Json::as_bool).unwrap_or(false),
            running: s.get("running").and_then(Json::as_bool).unwrap_or(false),
            ms: s.get("ms").and_then(Json::as_f64).unwrap_or(0.0),
            entities: num(s, "entities"),
            before: strings(s, "before"),
            after: strings(s, "after"),
            queries: s
                .get("queries")
                .and_then(Json::as_array)
                .into_iter()
                .flatten()
                .map(|q| (text(q, "text"), num(q, "entities")))
                .collect(),
        });
        if let Some(c) = s.get("children") {
            flatten(c, depth + 1, out);
        }
    }
}

impl EditorApp {
    fn ecs_available(&self) -> bool {
        self.engine.state() != PlayState::Edit && self.engine.scripts().ready()
    }

    /// Re-reads the worlds and the listed entities for the Hierarchy (at most twice a second unless `force`).
    /// `filter` is the Hierarchy search; `expanded` tells which worlds' entities are needed (all while searching).
    pub fn refresh_ecs_worlds(&mut self, filter: &str, expanded: &dyn Fn(usize) -> bool, force: bool) {
        let now = gui::get_time();
        let st = &mut self.tools.entities_window;
        if !force && st.worlds_time >= 0.0 && now - st.worlds_time < REFRESH && now >= st.worlds_time {
            return;
        }
        st.worlds_time = now;
        if !self.ecs_available() {
            self.tools.entities_window.worlds.clear();
            return;
        }
        let worlds = self.engine.scripts().call(&json!({"cmd": "entitiesWorlds"}));
        let mut out = Vec::new();
        for w in worlds.get("worlds").and_then(Json::as_array).into_iter().flatten() {
            let index = num(w, "index").max(0) as usize;
            let mut rows = WorldRows {
                index,
                name: text(w, "name"),
                entities: num(w, "entities").max(0) as usize,
                game_objects: num(w, "gameObjects").max(0) as usize,
                ..Default::default()
            };
            if !filter.is_empty() || expanded(index) {
                let list = self.engine.scripts().call(&json!({
                    "cmd": "entitiesList", "world": index, "filter": filter, "offset": 0, "limit": HIERARCHY_LIMIT}));
                rows.total = num(&list, "total").max(0) as usize;
                rows.listed = list
                    .get("entities")
                    .and_then(Json::as_array)
                    .into_iter()
                    .flatten()
                    .map(|e| (num(e, "index") as u32, num(e, "version") as u32, text(e, "name")))
                    .collect();
            } else {
                // Collapsed: the entity count tells whether the node can expand.
                rows.total = rows.entities.saturating_sub(rows.game_objects);
            }
            out.push(rows);
        }
        self.tools.entities_window.worlds = out;
    }

    /// Selects an entity for the Inspector (None: no entity).
    pub fn select_entity(&mut self, e: Option<EntityRef>) {
        if self.tools.entities_window.selected != e {
            self.tools.entities_window.selected = e;
            self.tools.entities_window.inspect = Json::Null;
            self.tools.entities_window.inspect_time = -1.0;
        }
        if e.is_some() {
            self.selected = 0;
            self.extra_selection.clear();
            self.selected_asset.clear();
        }
    }

    /// The Hierarchy row of a listed entity: its full version comes from the listing.
    /// `version` is the low 24 bits of the version, as the row id holds it.
    pub fn entity_of_row(&self, world: usize, index: u32, version: u32) -> Option<EntityRef> {
        let w = self.tools.entities_window.worlds.iter().find(|w| w.index == world)?;
        let e = w.listed.iter().find(|e| e.0 == index && e.1 & 0xFF_FFFF == version)?;
        Some(EntityRef { world, index, version: e.1 })
    }

    /// Re-reads the selected entity's components (four times a second unless `force`); clears the selection when
    /// Play mode ends or the entity is gone.
    pub fn refresh_entity_inspector(&mut self, force: bool) {
        let Some(e) = self.tools.entities_window.selected else { return };
        if !self.ecs_available() {
            self.select_entity(None);
            return;
        }
        let now = gui::get_time();
        let st = &mut self.tools.entities_window;
        if !force && st.inspect_time >= 0.0 && now - st.inspect_time < REFRESH * 0.5 && now >= st.inspect_time {
            return;
        }
        st.inspect_time = now;
        let j = self.engine.scripts().call(&json!({
            "cmd": "entitiesInspect", "world": e.world, "index": e.index, "version": e.version}));
        self.tools.entities_window.inspect = j;
    }

    /// The Inspector's content while an entity is selected (read-only).
    pub fn draw_entity_inspector(&mut self) {
        self.refresh_entity_inspector(false);
        self.toolkit_panel(
            "Entity Inspector",
            |f, _| {
                f.rebuilding(|a| a.tools.entities_window.inspect.to_string(), |f, a| a.build_entity_inspector(f), "");
            },
            None,
            0.0,
            0.0,
        );
    }

    fn build_entity_inspector(&mut self, f: &mut Form<EditorApp>) {
        let j = self.tools.entities_window.inspect.clone();
        f.begin_scroll("");
        if !j.get("exists").and_then(Json::as_bool).unwrap_or(false) {
            f.note(if j.is_null() { "Reading the entity…" } else { "The entity no longer exists." });
            f.end();
            return;
        }
        let world = self.tools.entities_window.selected.map(|e| e.world).unwrap_or(0);
        let world_name = self
            .tools
            .entities_window
            .worlds
            .iter()
            .find(|w| w.index == world)
            .map(|w| w.name.clone())
            .unwrap_or_default();
        f.header(&text(&j, "name"));
        f.note(&format!("{} in {}, chunk capacity {}", text(&j, "entity"), world_name, num(&j, "chunkCapacity")));
        // One-click jump from a linked Entity to its companion GameObject in the Hierarchy/Inspector.
        let linked_go = self
            .tools
            .entities_window
            .selected
            .and_then(|sel| {
                self.engine.ecs().borrow().world(sel.world as i32).and_then(|w| {
                    w.game_object_of_entity(zengine_ecs::Entity::new(sel.index as i32, sel.version as i32))
                })
            })
            .or_else(|| {
                j.get("components").and_then(Json::as_array).and_then(|arr| {
                    arr.iter().find(|c| text(c, "type").ends_with("CompanionLink")).and_then(|c| {
                        c.get("fields").and_then(Json::as_array).and_then(|fs| {
                            fs.iter()
                                .find(|fl| text(fl, "name") == "GameObjectId")
                                .and_then(|fl| text(fl, "value").parse::<u32>().ok())
                        })
                    })
                })
            });
        if let Some(go_id) = linked_go
            && go_id != 0
            && self.scene().get(go_id).is_some()
        {
            f.btn(
                "Select Companion GameObject",
                move |a| {
                    a.tools.entities_window.selected = None;
                    a.selected = go_id;
                },
                "",
            );
        }
        for c in j.get("components").and_then(Json::as_array).into_iter().flatten() {
            let mut title = text(c, "type");
            if c.get("enabled").and_then(Json::as_bool) == Some(false) {
                title += "  (disabled)";
            }
            let kind = text(c, "kind");
            if kind != "Data" {
                title += &format!("  [{kind}]");
            }
            f.begin_section(&title, true);
            if let Some(err) = c.get("error").and_then(Json::as_str) {
                f.note(err);
            }
            if let Some(n) = c.get("length").and_then(Json::as_i64) {
                f.info("Length", move |_| n.to_string());
            }
            if let Some(v) = c.get("value").and_then(Json::as_str) {
                let v = v.to_string();
                f.info("Value", move |_| v.clone());
            }
            for field in c.get("fields").and_then(Json::as_array).into_iter().flatten() {
                let v = text(field, "value");
                f.info(&crate::panels::panels::pretty(&text(field, "name")), move |_| v.clone());
            }
            f.end();
        }
        f.end();
    }

    // ------------------------------------------------------------------ Systems window

    /// Re-reads the systems of the shown world (twice a second unless `force`).
    pub fn refresh_ecs_systems(&mut self, force: bool) {
        let now = gui::get_time();
        let st = &mut self.tools.entities_window;
        if !force && st.systems_time >= 0.0 && now - st.systems_time < REFRESH && now >= st.systems_time {
            return;
        }
        st.systems_time = now;
        if !self.ecs_available() {
            self.tools.entities_window.systems.clear();
            return;
        }
        let world = self.tools.entities_window.systems_world;
        let j = self.engine.scripts().call(&json!({"cmd": "entitiesSystems", "world": world}));
        let mut rows = Vec::new();
        if let Some(list) = j.get("systems") {
            flatten(list, 0, &mut rows);
        }
        self.tools.entities_window.systems = rows;
    }

    /// Turns a system of the shown world on or off.
    pub fn set_ecs_system_enabled(&mut self, type_name: &str, on: bool) {
        let world = self.tools.entities_window.systems_world;
        self.engine.scripts().call(&json!({
            "cmd": "entitiesSetSystemEnabled", "world": world, "type": type_name, "enabled": on}));
        if let Some(s) = self.tools.entities_window.systems.iter_mut().find(|s| s.type_name == type_name) {
            s.enabled = on;
        }
    }

    pub fn draw_entity_systems(&mut self) {
        self.dock_window(
            "Systems",
            Vec2::new(760.0, 480.0),
            |a| &mut a.show.entity_systems,
            |app| app.toolkit_window("Systems", |f, app| app.build_entity_systems_ui(f), Some(SYSTEMS_USS), 0.0, 0.0),
        );
    }

    fn build_entity_systems_ui(&mut self, f: &mut Form<EditorApp>) {
        f.on_sync(|a| {
            a.refresh_ecs_worlds_for_systems();
            a.refresh_ecs_systems(false);
        });
        f.begin_toolbar();
        let names =
            |a: &EditorApp| -> Vec<String> { a.tools.entities_window.worlds.iter().map(|w| w.name.clone()).collect() };
        f.choice(
            "World",
            move |a| names(a),
            |a| {
                a.tools
                    .entities_window
                    .worlds
                    .iter()
                    .position(|w| w.index == a.tools.entities_window.systems_world)
                    .map_or(-1, |i| i as i32)
            },
            |a, i| {
                if let Some(w) = a.tools.entities_window.worlds.get(i.max(0) as usize) {
                    a.tools.entities_window.systems_world = w.index;
                    a.refresh_ecs_systems(true);
                }
            },
        );
        let search = f.text_at("", |a| &mut a.tools.entities_window.systems_filter, false);
        search.input().set_placeholder("Search systems");
        search.add_class("sys-search");
        f.end();
        let hint = f.note("Enter Play mode to see the systems of the ECS worlds.");
        f.show_if(hint, |a| a.tools.entities_window.systems.is_empty());

        f.begin_row("ed-table-header");
        for (name, cls, w) in [("", "", 22.0), ("System", "ed-cell--grow", 0.0), ("Entities", "ed-cell--right", 70.0)]
            .into_iter()
            .chain([("Time (ms)", "ed-cell--right", 80.0), ("Scheduling", "", 220.0)])
        {
            let l = f.text(name, &format!("ed-cell {cls}"));
            if w > 0.0 {
                l.set_style("width", &format!("{w}px"));
            }
        }
        f.end();
        let list = f.begin_scroll("sys-list");
        list.set_style("flex-grow", "1");
        // Rows are rebuilt when the tree changes; their numbers follow every frame.
        f.rebuilding(
            |a| {
                let st = &a.tools.entities_window;
                let mut k = format!("{}|{}|", st.systems_world, st.systems_filter);
                for s in &st.systems {
                    k += &format!("{}:{};", s.type_name, s.depth);
                }
                k
            },
            |b, a| a.build_system_rows(b),
            "",
        );
        f.end();
        f.rebuilding(
            |a| {
                let st = &a.tools.entities_window;
                let s = st.systems.iter().find(|s| s.type_name == st.selected_system);
                format!("{}|{:?}", st.selected_system, s.map(|s| (&s.queries, &s.before, &s.after)))
            },
            |b, a| a.build_system_details(b),
            "sys-details",
        );
    }

    /// The Systems window lists the worlds of the Hierarchy listing; refreshed here when the Hierarchy is closed.
    fn refresh_ecs_worlds_for_systems(&mut self) {
        if !self.show.hierarchy {
            self.refresh_ecs_worlds("", &|_| false, false);
        }
    }

    fn build_system_rows(&mut self, f: &mut Form<EditorApp>) {
        let filter = self.tools.entities_window.systems_filter.to_ascii_lowercase();
        let q = f.queue();
        for (i, s) in self.tools.entities_window.systems.iter().enumerate() {
            if !filter.is_empty() && !s.name.to_ascii_lowercase().contains(&filter) {
                continue;
            }
            let row = f.begin_row("sys-row");
            let ty = s.type_name.clone();
            {
                let (q, ty) = (q.clone(), ty.clone());
                row.register_callback(EventType::PointerDown, move |e| {
                    if e.button == 0 {
                        let ty = ty.clone();
                        q.push(move |a: &mut EditorApp| a.tools.entities_window.selected_system = ty);
                    }
                });
            }
            let at = move |a: &EditorApp| a.tools.entities_window.systems.get(i).cloned().unwrap_or_default();
            let toggle = f.bool(
                "",
                move |a| at(a).enabled,
                move |a, on| {
                    let ty = at(a).type_name;
                    a.set_ecs_system_enabled(&ty, on);
                },
            );
            toggle.add_class("sys-enabled");
            toggle.set_tooltip("Enabled (SystemState.Enabled)");
            let name = f.text(&s.name, "ed-cell ed-cell--grow sys-name");
            name.set_style("padding-left", &format!("{}px", 4 + s.depth * 14));
            if s.group {
                name.add_class("sys-name--group");
            }
            name.set_tooltip(&s.type_name);
            let cell = |f: &mut Form<EditorApp>, w: f32, cls: &str, v: Box<dyn Fn(&SystemRow) -> String>| {
                let l = f.dyn_text(move |a| v(&at(a)), &format!("ed-cell {cls}"));
                l.set_style("width", &format!("{w}px"));
            };
            cell(f, 70.0, "ed-cell--right", Box::new(|s| s.entities.to_string()));
            cell(f, 80.0, "ed-cell--right", Box::new(|s| if s.running { format!("{:.3}", s.ms) } else { "-".into() }));
            cell(f, 220.0, "", Box::new(|s| s.scheduling()));
            f.on_sync(move |a| {
                let sel = a.tools.entities_window.selected_system == ty;
                if row.has_class("sys-row--selected") != sel {
                    row.enable_class("sys-row--selected", sel);
                }
                let off = !at(a).enabled || !at(a).running;
                if row.has_class("sys-row--off") != off {
                    row.enable_class("sys-row--off", off);
                }
            });
            f.end();
        }
    }

    fn build_system_details(&mut self, f: &mut Form<EditorApp>) {
        let st = &self.tools.entities_window;
        let Some(s) = st.systems.iter().find(|s| s.type_name == st.selected_system).cloned() else {
            f.note("Select a system to see its queries.");
            return;
        };
        f.header(&s.type_name);
        let sched = s.scheduling();
        if !sched.is_empty() {
            f.info("Scheduling", move |_| sched.clone());
        }
        if s.queries.is_empty() {
            f.note("No queries.");
        }
        for (i, (desc, n)) in s.queries.iter().enumerate() {
            let line = format!("{desc}   — {n} entities");
            f.info(&format!("Query {}", i + 1), move |_| line.clone());
        }
    }
}

const SYSTEMS_USS: &str = r#"
.sys-search { flex-grow: 1; margin-left: 6px; }
.sys-row { flex-direction: row; align-items: center; min-height: 20px; padding: 0 4px; }
.sys-row:hover { background-color: var(--bg-raised); }
.sys-row--selected { background-color: var(--selection); }
.sys-row--off .ed-cell { color: var(--text-muted); }
.sys-enabled { width: 22px; flex-shrink: 0; margin: 0; }
.sys-name--group { -unity-font-style: bold; }
.sys-details { flex-shrink: 0; min-height: 90px; padding: 4px 6px; border-top-width: 1px; border-color: var(--line); }
"#;
