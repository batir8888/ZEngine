//! The main menu bar and context menus on UI Toolkit (C++ `MenusUITK.cpp` and `BuildMainMenus` of
//! EditorApp.cpp). Menu code goes through the menu adapter ([`crate::menu`]): it is recorded into toolkit menus
//! when shown, and the chosen item is run by replaying the code at the start of the next frame (so actions run
//! outside event dispatch and may open windows, dialogs and pickers).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zengine_core::Json;
use zengine_engine::PlayState;
use zengine_math::{Quat, Vec2, Vec3};
use zengine_ui::uitk::{self, Button, Element, EventType, Handle, Key, MenuItem, StyleSheet, VisualElement};

use crate::app::{Dialog, EDITOR_VERSION, EditorApp, build_id};
use crate::form::{self, Form};
use crate::gui;
use crate::host::UiHost;
use crate::menu;
use crate::platform;

/// Menu code that can be replayed: records a menu, then runs the chosen item.
pub type MenuBuild = Rc<dyn Fn(&mut EditorApp)>;
type Activations = Rc<RefCell<Vec<(MenuBuild, Vec<i32>)>>>;
type DeferredQueue = Rc<RefCell<Vec<Box<dyn FnOnce(&mut EditorApp)>>>>;

/// Menus and popups (C++ `menuActivations_`, `menuPopups_`, `popupForm_` ...).
#[derive(Default)]
pub struct MenuState {
    /// Chosen items: replayed at the start of the next frame.
    pub activations: Activations,
    /// Picks of search lists, run at the start of the next frame.
    pub deferred: DeferredQueue,
    /// The panel showing context menus, popup forms and search lists over the whole window.
    pub popups: Option<UiHost>,
    pub popup_form: Option<Form<EditorApp>>,
    pub popup_form_layer: u32,
    /// Index of the open main menu (-1: none).
    pub bar_open: Rc<Cell<i32>>,
    pub bar_origin: Vec2,
    pub popup_focus: bool,
    installed: bool,
}

const MENU_BAR_USS: &str = r#"
.mb { flex-direction: row; align-items: center; flex-shrink: 0; }
.mb-title { min-height: 0; padding: 0 7px; margin: 0; border-width: 0; border-radius: var(--radius); background-color: rgba(0, 0, 0, 0); }
"#;

thread_local! {
    static MENU_BAR_SHEET: Rc<StyleSheet> = StyleSheet::parse(MENU_BAR_USS, "builtin:menubar.uss");
}

impl EditorApp {
    // ------------------------------------------------------------------ the main menus

    /// The main menus (File, Edit, GameObject, Assets, Window, script menus, Help) in menu-adapter calls.
    pub fn build_main_menus(&mut self) {
        let editing = self.engine.state() == PlayState::Edit;
        let has_sel = self.selected_object().is_some();
        if menu::begin_menu("File", true) {
            if menu::menu_item("New Scene", self.shortcut_text("File/New Scene").as_deref(), false, editing) {
                self.new_scene_command();
            }
            if menu::begin_menu("Open Scene", editing) {
                let scenes: Vec<String> = self
                    .db()
                    .all()
                    .iter()
                    .filter(|r| r.asset_type == zengine_assets::AssetType::Scene)
                    .map(|r| r.path.clone())
                    .collect();
                for s in scenes {
                    if menu::menu_item(&s, None, false, true) {
                        self.request_open_scene(&s);
                    }
                }
                menu::end_menu();
            }
            let recent = self.recent_scenes();
            if menu::begin_menu("Open Recent Scene", editing && !recent.is_empty()) {
                for (i, s) in recent.iter().enumerate() {
                    let label = format!("{}##recent{i}", s);
                    if menu::menu_item(&label, None, *s == self.scene().path, true) {
                        self.request_open_scene(s);
                    }
                }
                menu::separator();
                if menu::menu_item("Clear Recent Scenes", None, false, true) {
                    self.clear_recent_scenes();
                }
                menu::end_menu();
            }
            if menu::menu_item("Save", self.shortcut_text("File/Save").as_deref(), false, editing) {
                self.save_current_scene(false);
            }
            if menu::menu_item("Save As...", self.shortcut_text("File/Save As...").as_deref(), false, editing) {
                self.save_current_scene(true);
            }
            menu::separator();
            if menu::menu_item("Open Project...", None, false, true) {
                self.open_project_dialog();
            }
            if menu::menu_item("New Project...", None, false, true) {
                self.open_new_project_dialog();
            }
            menu::separator();
            if menu::menu_item(
                "Build Profiles...",
                self.shortcut_text("File/Build Profiles...").as_deref(),
                false,
                true,
            ) {
                self.show.build = true;
            }
            if menu::menu_item("Build And Run", self.shortcut_text("File/Build And Run").as_deref(), false, editing) {
                self.request_build_and_run();
            }
            self.draw_script_menu_items("File/", 0, true);
            menu::separator();
            if menu::menu_item("Exit", Some("Alt+F4"), false, true)
                && let Some(w) = self.window.as_mut()
            {
                w.request_close();
            }
            menu::end_menu();
        }
        if menu::begin_menu("Edit", true) {
            let undo_label =
                if self.undo.can_undo() { format!("Undo {}", self.undo.undo_label()) } else { "Undo".into() };
            if menu::menu_item(
                &undo_label,
                self.shortcut_text("Edit/Undo").as_deref(),
                false,
                editing && self.undo.can_undo(),
            ) {
                self.do_undo();
            }
            if menu::menu_item(
                "Redo",
                self.shortcut_text("Edit/Redo").as_deref(),
                false,
                editing && self.undo.can_redo(),
            ) {
                self.do_redo();
            }
            menu::separator();
            let asset_sel = !self.selected_asset.is_empty();
            if menu::menu_item(
                "Cut",
                self.shortcut_text("Edit/Cut").as_deref(),
                false,
                (editing && has_sel) || asset_sel,
            ) {
                self.cut_command();
            }
            if menu::menu_item("Copy", self.shortcut_text("Edit/Copy").as_deref(), false, has_sel || asset_sel) {
                self.copy_command();
            }
            let can_paste = (editing && self.clipboard_has_objects()) || self.clipboard_has_assets();
            if menu::menu_item("Paste", self.shortcut_text("Edit/Paste").as_deref(), false, can_paste) {
                self.paste_command();
            }
            if menu::menu_item("Duplicate", self.shortcut_text("Edit/Duplicate").as_deref(), false, has_sel) {
                self.duplicate_selection();
            }
            if menu::menu_item("Delete", self.shortcut_text("Edit/Delete").as_deref(), false, has_sel) {
                self.delete_selected();
            }
            menu::separator();
            if menu::menu_item("Select All", self.shortcut_text("Edit/Select All").as_deref(), false, true) {
                self.select_all_objects();
            }
            let any_sel = has_sel || !self.selected_asset.is_empty();
            if menu::menu_item("Deselect All", self.shortcut_text("Edit/Deselect All").as_deref(), false, any_sel) {
                self.deselect_all();
            }
            let (back, fwd) = (!self.selection_back.is_empty(), !self.selection_forward.is_empty());
            if menu::menu_item("Selection Back", self.shortcut_text("Edit/Selection Back").as_deref(), false, back) {
                self.selection_step(true);
            }
            let fwd_key = self.shortcut_text("Edit/Selection Forward");
            if menu::menu_item("Selection Forward", fwd_key.as_deref(), false, fwd) {
                self.selection_step(false);
            }
            menu::separator();
            if menu::menu_item(
                "Frame Selected",
                self.shortcut_text("Scene View/Frame Selected").as_deref(),
                false,
                has_sel,
            ) {
                self.focus_selection();
            }
            if menu::menu_item("Search...", self.shortcut_text("Edit/Search...").as_deref(), false, true) {
                self.open_search();
            }
            menu::separator();
            if menu::menu_item("Play", self.shortcut_text("Edit/Play").as_deref(), !editing, true) {
                self.run_command("Edit/Play");
            }
            let paused = self.engine.state() == PlayState::Paused;
            if menu::menu_item("Pause", self.shortcut_text("Edit/Pause").as_deref(), paused, !editing) {
                self.run_command("Edit/Pause");
            }
            if menu::menu_item("Step", self.shortcut_text("Edit/Step").as_deref(), false, !editing) {
                self.run_command("Edit/Step");
            }
            menu::separator();
            if menu::menu_item("Project Settings...", None, false, true) {
                self.show.settings = true;
            }
            if menu::menu_item("Preferences...", None, false, true) {
                self.show.prefs = true;
            }
            if menu::menu_item("Shortcuts...", None, false, true) {
                self.show.shortcuts = true;
            }
            self.draw_script_menu_items("Edit/", 0, true);
            menu::end_menu();
        }
        if menu::begin_menu("GameObject", true) {
            if menu::menu_item("Create Empty", self.shortcut_text("GameObject/Create Empty").as_deref(), false, true) {
                self.create_object("GameObject", None);
            }
            if menu::menu_item(
                "Group Selection",
                self.shortcut_text("GameObject/Group Selection").as_deref(),
                false,
                editing && has_sel,
            ) {
                self.group_selection();
            }
            if menu::begin_menu("3D Object", true) {
                for n in ["Cube", "Sphere", "Capsule", "Cylinder", "Plane", "Quad"] {
                    if menu::menu_item(n, None, false, true) {
                        self.create_object(n, Some(n));
                    }
                }
                if menu::menu_item("Terrain", None, false, true) {
                    let go = self.create_object("Terrain", None);
                    let mut scene = self.scene_mut();
                    scene.add_component(go, "Terrain");
                    // Centred on the origin.
                    scene.transform_mut(go).local_position = Vec3::new(-50.0, 0.0, -50.0);
                    drop(scene);
                    self.terrain_sculpt_requested();
                }
                menu::end_menu();
            }
            if menu::begin_menu("Light", true) {
                for (i, n) in ["Directional Light", "Point Light", "Spot Light"].into_iter().enumerate() {
                    if menu::menu_item(n, None, false, true) {
                        let go = self.create_object(n, None);
                        let mut scene = self.scene_mut();
                        if let Some(c) = scene.add_component(go, "Light")
                            && let Some(l) = scene.get_as_mut::<zengine_scene::components::Light>(c)
                        {
                            l.light_type = i as i32;
                        }
                        let mut t = scene.transform_mut(go);
                        if i == 0 {
                            t.local_rotation = Quat::euler(Vec3::new(50.0, -30.0, 0.0));
                        } else {
                            t.local_position = Vec3::new(0.0, 3.0, 0.0);
                        }
                        if i == 2 {
                            t.local_rotation = Quat::euler(Vec3::new(90.0, 0.0, 0.0));
                        }
                    }
                }
                menu::end_menu();
            }
            if menu::menu_item("Camera", None, false, true) {
                let go = self.create_object("Camera", None);
                let mut scene = self.scene_mut();
                scene.add_component(go, "Camera");
                scene.transform_mut(go).local_position = Vec3::new(0.0, 1.5, -6.0);
            }
            if menu::begin_menu("2D Object", true) {
                if menu::menu_item("Sprite", None, false, true) {
                    let go = self.create_object("Sprite", None);
                    self.scene_mut().add_component(go, "SpriteRenderer");
                }
                if menu::begin_menu("Tilemap", true) {
                    for (label, layout) in [
                        ("Rectangular", 0),
                        ("Hexagonal (pointy top)", 1),
                        ("Hexagonal (flat top)", 2),
                        ("Isometric", 3),
                    ] {
                        if menu::menu_item(label, None, false, true) {
                            self.create_tilemap_object(layout);
                        }
                    }
                    menu::end_menu();
                }
                menu::end_menu();
            }
            if menu::menu_item("Sprite", None, false, true) {
                let go = self.create_object("Sprite", None);
                self.scene_mut().add_component(go, "SpriteRenderer");
            }
            if menu::menu_item("Particle System", None, false, true) {
                let go = self.create_object("Particle System", None);
                let mut scene = self.scene_mut();
                scene.add_component(go, "ParticleSystem");
                let mut t = scene.transform_mut(go);
                t.local_position = Vec3::new(0.0, 0.5, 0.0);
                // Emit upwards.
                t.local_rotation = Quat::euler(Vec3::new(-90.0, 0.0, 0.0));
            }
            if menu::begin_menu("UI", true) {
                for n in ["Canvas", "Panel", "Text", "Image", "Button", "Toggle", "Slider"] {
                    if menu::menu_item(n, None, false, true) {
                        self.create_ui_element(n);
                    }
                }
                menu::end_menu();
            }
            self.draw_script_menu_items("GameObject/", 0, true);
            menu::end_menu();
        }
        if menu::begin_menu("Assets", true) {
            let folder = self.current_folder.clone();
            if menu::menu_item("Create Material", None, false, true) {
                self.db().create_material_asset(&folder, "New Material");
            }
            if menu::menu_item("Create C# Script", None, false, true) {
                zengine_script::templates::create_script_asset(&mut self.db(), &folder, "NewBehaviour");
            }
            if menu::menu_item("Create Animation Clip", None, false, true) {
                let clip = zengine_anim::AnimationClip { name: "New Animation".into(), ..Default::default() };
                let text = crate::json_dump(&clip.to_json(), 2) + "\n";
                self.db().create_text_asset(&folder, "New Animation", ".anim", &text);
            }
            if menu::menu_item("Create Animator Controller", None, false, true) {
                zengine_anim::create_controller_asset(&mut self.db(), &folder, "New Controller");
            }
            if menu::menu_item("Create Folder", None, false, true) {
                let mut db = self.db();
                let p = db.unique_path(&folder, "New Folder", "");
                let _ = std::fs::create_dir_all(db.absolute_path(&p));
                db.refresh();
            }
            menu::separator();
            if menu::menu_item("Refresh", None, false, true) {
                self.db().refresh();
                if editing {
                    self.engine.rebuild_scripts();
                }
            }
            if menu::menu_item("Reimport All", None, false, true) {
                {
                    let mut db = self.db();
                    db.invalidate_caches();
                    db.refresh();
                }
                self.set_status("All assets reimported", 0);
            }
            menu::separator();
            if menu::menu_item("Import New Asset...", None, false, true) {
                self.import_new_assets();
            }
            if menu::menu_item("Import Package...", None, false, true)
                && let Some(f) = platform::pick_open_file("Import package", "zenginepackage")
            {
                self.open_import_package(&f);
            }
            let can_export = !self.selected_asset.is_empty() || self.current_folder != "Assets";
            if menu::menu_item("Export Package...", None, false, can_export) {
                let root = if self.selected_asset.is_empty() {
                    self.current_folder.clone()
                } else {
                    self.selected_asset.clone()
                };
                self.open_export_package(&[root]);
            }
            if menu::menu_item("Open C# Project", None, false, true) {
                self.open_csharp_project();
            }
            self.draw_script_menu_items("Assets/", 0, true);
            menu::end_menu();
        }
        if menu::begin_menu("Window", true) {
            self.draw_layout_menu(true);
            menu::separator();
            self.draw_window_panel_items();
            menu::separator();
            let st = |a: &EditorApp, id: &str| a.shortcut_text(id);
            let s = st(self, "Window/Hierarchy");
            menu::menu_item_toggle("Hierarchy", s.as_deref(), &mut self.show.hierarchy, true);
            let s = st(self, "Window/Inspector");
            menu::menu_item_toggle("Inspector", s.as_deref(), &mut self.show.inspector, true);
            let s = st(self, "Window/Project");
            menu::menu_item_toggle("Project", s.as_deref(), &mut self.show.project, true);
            let s = st(self, "Window/Console");
            menu::menu_item_toggle("Console", s.as_deref(), &mut self.show.console, true);
            let s = st(self, "Window/Scene");
            menu::menu_item_toggle("Scene", s.as_deref(), &mut self.show.scene, true);
            let s = st(self, "Window/Game");
            menu::menu_item_toggle("Game", s.as_deref(), &mut self.show.game, true);
            menu::menu_item_toggle("Multiplayer Play Mode", None, &mut self.multiplayer.open, true);
            let s = st(self, "Window/Animation");
            menu::menu_item_toggle("Animation", s.as_deref(), &mut self.show.animation, true);
            menu::menu_item_toggle("Animator", None, &mut self.show.animator, true);
            let s = st(self, "Window/Profiler");
            menu::menu_item_toggle("Profiler", s.as_deref(), &mut self.show.profiler, true);
            menu::menu_item_toggle("Background Tasks", None, &mut self.show.tasks, true);
            menu::menu_item_toggle("Physics Debugger", None, &mut self.show.physics_debugger, true);
            menu::menu_item_toggle("Frame Debugger", None, &mut self.show.frame_debugger, true);
            menu::menu_item_toggle("Memory Profiler", None, &mut self.show.memory_profiler, true);
            if menu::begin_menu("Entities", true) {
                menu::menu_item_toggle("Systems", None, &mut self.show.entity_systems, true);
                menu::end_menu();
            }
            menu::menu_item_toggle("Version Control", None, &mut self.show.vcs, true);
            menu::menu_item_toggle("Package Manager", None, &mut self.show.packages, true);
            menu::menu_item_toggle("Navigation", None, &mut self.show.navigation, true);
            menu::menu_item_toggle("Tile Palette", None, &mut self.show.tile_palette, true);
            if menu::begin_menu("UI Toolkit", true) {
                menu::menu_item_toggle("Samples", None, &mut self.show.uitk_samples, true);
                menu::menu_item_toggle("Debugger", None, &mut self.show.uitk_debugger, true);
                menu::menu_item_toggle("UI Builder", None, &mut self.show.ui_builder, true);
                menu::end_menu();
            }
            menu::menu_item_toggle("Timeline", None, &mut self.show.timeline, true);
            menu::menu_item_toggle("Test Runner", None, &mut self.show.test_runner, true);
            menu::menu_item_toggle("Lighting", None, &mut self.show.lighting, true);
            menu::separator();
            self.draw_script_menu_items("Window/", 0, true);
            self.draw_script_window_menu();
            menu::end_menu();
        }
        self.draw_script_top_menus();
        if menu::begin_menu("Help", true) {
            menu::menu_item(&format!("ZEngine {EDITOR_VERSION} (build {})", build_id()), None, false, false);
            menu::menu_item("ZEngine — Rust core, .NET 11 / C# 15 scripting on CoreCLR", None, false, false);
            menu::end_menu();
        }
    }

    /// File > Open Project...: a folder picker (when available), then a new editor process.
    pub fn open_project_dialog(&mut self) {
        if let Some(p) = platform::pick_folder("Open ZEngine project folder") {
            if zengine_engine::is_project_directory(&p) {
                self.relaunch_with_project(&p);
            } else {
                self.set_status("Not a ZEngine project (ProjectSettings/ProjectSettings.json missing)", 0);
            }
        } else {
            self.set_status("Folder dialogs are not available: start the editor with the project folder", 1);
        }
    }

    pub fn open_new_project_dialog(&mut self) {
        self.dialog = Dialog::NewProject;
        self.name_buf = "My Project".into();
        self.path_buf = platform::default_projects_dir().to_string_lossy().into_owned();
    }

    // ------------------------------------------------------------------ the menu bar

    /// The menu titles in the title bar (opening a title shows its menu under it).
    pub fn build_menu_bar_ui(&mut self, f: &mut Form<EditorApp>) {
        f.root().add_style_sheet(MENU_BAR_SHEET.with(|s| s.clone()));
        f.begin_box("mb");
        // Titles follow the menus (scripts may add top-level menus).
        let titles: Rc<RefCell<Vec<(String, bool)>>> = Rc::new(RefCell::new(Vec::new()));
        let t2 = titles.clone();
        f.rebuilding(
            move |a| {
                let t = menu::titles(&mut || a.build_main_menus());
                let k = t.iter().map(|(s, on)| format!("{s}{}|", if *on { "1" } else { "0" })).collect();
                *t2.borrow_mut() = t;
                k
            },
            move |b, _a| {
                b.current().set_style("flex-direction", "row");
                b.current().set_style("align-items", "center");
                b.current().set_style("height", "100%");
                let buttons: Rc<RefCell<Vec<Handle<Button>>>> = Rc::new(RefCell::new(Vec::new()));
                for (i, (title, enabled)) in titles.borrow().iter().enumerate() {
                    let bs = buttons.clone();
                    let t = b.btn(title, move |a| a.open_main_menu(i as i32, &bs.borrow()), "mb-title");
                    t.set_enabled(*enabled);
                    buttons.borrow_mut().push(t);
                }
                // Like a desktop menu bar: while a menu is open, moving onto another title switches to it (polled:
                // the open menu's layer covers the bar).
                let bs = buttons.clone();
                b.on_sync(move |a| {
                    let open = a.menus.bar_open.get();
                    if open < 0 {
                        return;
                    }
                    let m = gui::mouse_pos();
                    let p = Vec2::new(m.x - a.menus.bar_origin.x, m.y - a.menus.bar_origin.y);
                    let hit = bs.borrow().iter().position(|t| {
                        let r = t.world_bound();
                        t.enabled_in_hierarchy() && p.x >= r.x && p.x < r.right() && p.y >= r.y && p.y < r.bottom()
                    });
                    if let Some(i) = hit
                        && i as i32 != open
                    {
                        let list = bs.borrow().clone();
                        a.open_main_menu(i as i32, &list);
                    }
                });
            },
            "",
        );
        f.end();
    }

    /// Opens a title's menu under it (the whole bar is recorded so paths include the title index).
    pub fn open_main_menu(&mut self, index: i32, buttons: &[Handle<Button>]) {
        let Some(&t) = buttons.get(index as usize) else { return };
        let Some(panel) = t.panel() else { return };
        uitk::close_menus(&panel);
        for o in buttons {
            o.remove_class("mb-title--open");
        }
        let build: MenuBuild = Rc::new(|a: &mut EditorApp| a.build_main_menus());
        let tree = self.record_menu(build);
        let Some(item) = tree.into_iter().nth(index as usize).filter(|i| !i.children.is_empty()) else { return };
        let wb = t.world_bound();
        let m = uitk::show_menu(&panel, Vec2::new(wb.x, wb.bottom()), item.children, 0.0);
        self.menus.bar_open.set(index);
        t.add_class("mb-title--open");
        let open = self.menus.bar_open.clone();
        uitk::on_menu_closed(m, move || {
            t.remove_class("mb-title--open");
            if open.get() == index {
                open.set(-1);
            }
        });
    }

    /// Records `build` as toolkit menu items whose choice is replayed at the start of the next frame.
    pub fn record_menu(&mut self, build: MenuBuild) -> Vec<MenuItem> {
        let q = self.menus.activations.clone();
        let b2 = build.clone();
        menu::record(&mut || build(self), Rc::new(move |path: &[i32]| q.borrow_mut().push((b2.clone(), path.to_vec()))))
    }

    // ------------------------------------------------------------------ popups

    /// The panel of context menus, popup forms and search lists (over the whole window).
    pub fn menu_popup_host(&mut self) -> &mut UiHost {
        let host = self.menus.popups.get_or_insert_with(|| {
            let h = UiHost::new("Menus");
            h.root().set_inline_style("background-color: rgba(0, 0, 0, 0)");
            h
        });
        let vp = gui::main_viewport();
        let p = host.panel();
        let s = p.scale.get();
        p.set_size(vp.size.x / s, vp.size.y / s);
        host
    }

    /// Opens a context menu built by `build` at a screen position (the mouse when None).
    pub fn open_menu(&mut self, build: impl Fn(&mut EditorApp) + 'static, screen_pos: Option<Vec2>) {
        let items = self.record_menu(Rc::new(build));
        self.show_menu_items(items, screen_pos);
    }

    pub fn show_menu_items(&mut self, items: Vec<MenuItem>, screen_pos: Option<Vec2>) {
        if items.is_empty() {
            return;
        }
        let vp = gui::main_viewport();
        let pos = screen_pos.unwrap_or_else(gui::mouse_pos);
        let panel = self.menu_popup_host().panel().clone();
        uitk::close_menus(&panel);
        let s = panel.scale.get();
        uitk::show_menu(&panel, Vec2::new((pos.x - vp.pos.x) / s, (pos.y - vp.pos.y) / s), items, 0.0);
        self.menus.popup_focus = true;
    }

    /// A small settings form in a popup at a screen position (closes on Escape or a click outside).
    pub fn open_popup_form(
        &mut self,
        build: impl FnOnce(&mut Form<EditorApp>, &mut EditorApp),
        screen_pos: Vec2,
        width: f32,
    ) {
        let panel = self.menu_popup_host().panel().clone();
        uitk::close_menus(&panel);
        let vp = gui::main_viewport();
        let layer = VisualElement::new();
        layer.add_class("unity-menu-layer");
        layer.set_inline_style("position: absolute; left: 0; top: 0; right: 0; bottom: 0");
        layer.set_focusable(true);
        let wp = Rc::downgrade(&panel);
        let l = layer.el();
        {
            let wp = wp.clone();
            layer.register_callback(EventType::PointerDown, move |e| {
                if e.target == Some(l)
                    && let Some(p) = wp.upgrade()
                {
                    uitk::close_menus(&p);
                    e.stop_propagation();
                }
            });
        }
        layer.register_callback(EventType::KeyDown, move |e| {
            if e.key == Key::Escape
                && let Some(p) = wp.upgrade()
            {
                uitk::close_menus(&p);
                e.stop_propagation();
            }
        });
        let bx = VisualElement::new();
        bx.add_class("ed-popup");
        bx.add_class("ed-window");
        let s = panel.scale.get();
        let x = ((screen_pos.x - vp.pos.x) / s).min(panel.size().x - width - 4.0).max(0.0);
        bx.set_inline_style(&format!(
            "position: absolute; left: {}; top: {}; width: {}",
            form::px(x),
            form::px((screen_pos.y - vp.pos.y) / s),
            form::px(width)
        ));
        let bp: Element = layer.el().hierarchy_add(bx).el();
        let lp = panel.overlay().hierarchy_add(layer).el();
        let mut f = Form::new(bp);
        build(&mut f, self);
        self.menus.popup_form = Some(f);
        self.menus.popup_form_layer = lp.handle();
        lp.focus();
        self.menus.popup_focus = true;
    }

    /// A searchable list popup; `pick` runs at the start of the next frame.
    pub fn open_search_list(
        &mut self,
        items: Vec<(String, Json)>,
        pick: impl Fn(&mut EditorApp, &Json) + 'static,
        screen_pos: Vec2,
        width: f32,
    ) {
        let panel = self.menu_popup_host().panel().clone();
        uitk::close_menus(&panel);
        let vp = gui::main_viewport();
        let s = panel.scale.get();
        let q = self.menus.deferred.clone();
        let pick = Rc::new(pick);
        form::show_search_popup(
            &panel,
            Vec2::new((screen_pos.x - vp.pos.x) / s, (screen_pos.y - vp.pos.y) / s),
            width,
            items,
            Rc::new(move |v: &Json| {
                let (pick, v) = (pick.clone(), v.clone());
                q.borrow_mut().push(Box::new(move |a: &mut EditorApp| pick(a, &v)));
            }),
        );
        self.menus.popup_focus = true;
    }

    /// Runs the menu items chosen last frame (actions may open windows, dialogs and file pickers).
    pub fn run_menu_activations(&mut self) {
        if !self.menus.installed {
            self.menus.installed = true;
            // Popup menus of canvases (menu::begin_popup) become toolkit menus.
            menu::set_toolkit_popups(
                Some(Rc::new(|| true)),
                Some(Rc::new(|items: Vec<MenuItem>| crate::app::defer(move |a| a.show_menu_items(items, None)))),
            );
        }
        let pending = std::mem::take(&mut *self.menus.activations.borrow_mut());
        for (build, path) in pending {
            menu::activate(&mut || build(self), &path);
        }
        let deferred = std::mem::take(&mut *self.menus.deferred.borrow_mut());
        for f in deferred {
            f(self);
        }
    }

    /// The popup panel above every window (while something is open).
    pub fn draw_menu_popups(&mut self) {
        if self.menus.popups.is_none() {
            return;
        }
        // A popup form lives as long as its layer; its fields follow the data every frame.
        if let Some(mut f) = self.menus.popup_form.take() {
            let alive = Element::from_handle(self.menus.popup_form_layer).is_some_and(|l| l.parent().is_some());
            if alive {
                f.sync(self);
                self.menus.popup_form = Some(f);
            }
        }
        let host = self.menus.popups.as_mut().expect("popups");
        // Closing is deferred by a frame: keep drawing until the overlay is empty.
        if host.panel().overlay().child_count() == 0 {
            host.panel().update(gui::delta_time());
            return;
        }
        let vp = gui::main_viewport();
        gui::set_next_window_pos(vp.pos);
        gui::set_next_window_size(vp.size);
        if std::mem::take(&mut self.menus.popup_focus) {
            gui::set_next_window_focus();
        }
        gui::begin("##menupopups", gui::flags::TOPMOST);
        if let Some(w) = gui::current_window() {
            gui::bring_window_to_display_front(w);
        }
        self.menus.popups.as_mut().expect("popups").draw("menus", Vec2::default());
        gui::end();
        if let Some(mut f) = self.menus.popup_form.take() {
            f.apply(self);
            if self.menus.popup_form.is_none() {
                self.menus.popup_form = Some(f);
            }
        }
    }

    /// Undo History (main toolbar): the scene's undo steps, oldest first; choosing one undoes or redoes up to it.
    pub fn draw_undo_history_menu(&mut self) {
        let u = self.undo.undo_labels().to_vec();
        let r = self.undo.redo_labels().to_vec();
        let editing = self.editing();
        if u.is_empty() && r.is_empty() {
            menu::menu_item("Nothing to undo", None, false, false);
            return;
        }
        let cur = u.len();
        let total = u.len() + r.len();
        let label = |i: usize| -> String {
            if i == 0 {
                "Scene loaded".into()
            } else if i <= cur {
                u[i - 1].clone()
            } else {
                r[r.len() - (i - cur)].clone()
            }
        };
        const SHOWN: usize = 40;
        let first = total.saturating_sub(SHOWN);
        if first > 0 {
            menu::menu_item(&format!("({first} older steps)"), None, false, false);
        }
        for i in first..=total {
            if menu::menu_item(&format!("{}##{i}", label(i)), None, i == cur, editing && i != cur) {
                for _ in i..cur {
                    self.do_undo();
                }
                for _ in cur..i {
                    self.do_redo();
                }
            }
        }
    }
}
