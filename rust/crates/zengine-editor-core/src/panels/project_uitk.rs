//! The Project window's content on UI Toolkit (C++ `ProjectUITK.cpp`): folder tree, breadcrumb, search, tile size,
//! asset tiles with thumbnails (textures, material colours, type glyphs, version-control badges), selection,
//! double-click to open, rename in place, drag & drop (assets out, moves into folders), context menus.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use zengine_assets::{AssetRecord, AssetType};
use zengine_core::Json;
use zengine_engine::Engine;
use zengine_math::{Color, Vec2};
use zengine_project::VcsState;
use zengine_ui::uitk::{
    self, Button, Element, EventType, Handle, Image, Label, Owned, PickingMode, Rect, ScrollMode, ScrollView, Slider,
    TextAnchor, TextField, TreeView, VisualElement,
};

use crate::app::EditorApp;
use crate::form::{Form, Queue};
use crate::host::DragPayload;
use crate::panels::panels::{parent_of, project_asset_color};
use crate::{gui, icons, theme};

const PROJECT_USS: &str = r#"
.proj-toolbar { flex-direction: row; align-items: center; padding: 1px 3px; flex-shrink: 0; border-bottom-width: 1px; border-color: var(--line); background-color: var(--bg-header); }
.proj-toolbar .unity-button { min-height: 19px; margin: 0 2px; background-color: rgba(0, 0, 0, 0); border-width: 0; }
.proj-toolbar .unity-button:hover { background-color: var(--bg-raised); }
.proj-crumbs { flex-direction: row; align-items: center; flex-grow: 1; flex-shrink: 1; overflow: hidden; margin-left: 6px; }
.proj-crumb { min-height: 18px; padding: 0 5px; margin: 0; background-color: rgba(0, 0, 0, 0); border-width: 0; }
.proj-crumb:hover { background-color: var(--button-hover); }
.proj-sep { padding: 0 1px; color: var(--text-muted); }
.proj-search { width: 140px; margin: 0 4px; }
.proj-size { width: 100px; margin: 0; }
.proj-main { flex-direction: row; flex-grow: 1; }
.proj-folders { width: 190px; flex-grow: 0; flex-shrink: 0; border-right-width: 1px; border-color: var(--line); }
.proj-folder { flex-direction: row; align-items: center; flex-grow: 1; }
.proj-folder-icon { width: 14px; height: 11px; margin-right: 4px; flex-shrink: 0; }
.proj-folder-name { padding: 0; white-space: nowrap; }
.proj-folder--drop { background-color: var(--accent-soft); }
.proj-folder--cut { opacity: 0.5; }
.proj-grid-scroll { flex-grow: 1; }
.proj-grid { flex-direction: row; flex-wrap: wrap; padding: 6px; }
.proj-tile { margin: 3px; border-radius: 4px; }
.proj-tile:hover { background-color: var(--row-hover); }
.proj-tile--selected { background-color: var(--selection); }
.proj-tile--selected:hover { background-color: var(--selection); }
.proj-tile--drop { background-color: var(--accent-soft); }
.proj-tile--cut { opacity: 0.5; }
.proj-icon { margin: 6px 6px 0 6px; flex-grow: 1; }
.proj-label { -unity-text-align: upper-center; padding: 0 3px 4px 3px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; font-size: 90%; }
.proj-empty { color: var(--text-muted); padding: 12px; }
.proj-rename { position: absolute; }
"#;

/// Folder ids of the folder tree (id 0 is the invisible root) and O(1) parent -> children index.
#[derive(Default)]
struct Folders {
    ids: HashMap<String, u64>,
    paths: Vec<String>,
    /// Indexed once per `AssetDatabase::version()` to avoid O(folders * assets) scans in `folder_children`.
    index_version: u64,
    children_by_parent: HashMap<String, Vec<String>>,
}

impl Folders {
    fn id(&mut self, path: &str) -> u64 {
        if self.paths.is_empty() {
            self.paths.push(String::new());
        }
        if let Some(&i) = self.ids.get(path) {
            return i;
        }
        self.paths.push(path.to_string());
        let i = self.paths.len() as u64 - 1;
        self.ids.insert(path.to_string(), i);
        i
    }
    fn path(&self, id: u64) -> Option<String> {
        self.paths.get(id as usize).cloned()
    }
    fn ensure_index(&mut self, db: &zengine_assets::AssetDatabase) {
        let ver = db.version();
        if self.index_version == ver && !self.children_by_parent.is_empty() {
            return;
        }
        self.index_version = ver;
        self.children_by_parent.clear();
        for r in db.all() {
            if r.is_folder {
                let parent = parent_of(&r.path);
                if parent != r.path {
                    self.children_by_parent.entry(parent).or_default().push(r.path.clone());
                }
            }
        }
        for list in self.children_by_parent.values_mut() {
            list.sort();
        }
    }
}

pub struct State {
    /// The search text and the tile size.
    pub filter: String,
    pub tile_size: f32,
    folders: Rc<RefCell<Folders>>,
    tree: Option<Handle<TreeView>>,
    grid_scroll: Option<Handle<ScrollView>>,
    grid: Option<Element>,
    crumbs: Option<Element>,
    search: Option<Handle<TextField>>,
    /// Sorted asset list cached for `(current_folder, filter, db_version)`.
    items_key: Option<(String, String, u64)>,
    items: Vec<AssetRecord>,
    /// Virtualised window built into `grid`: `(first_idx, end_idx, cols, tile_bits, vcs_badge_ver, items_rev)`.
    window_built: Option<(usize, usize, usize, u32, u64, u64)>,
    items_rev: u64,
    /// Lazily loaded material swatch colours cached by `(guid, db_version)` so opening a folder never stalls.
    mat_colors_ver: u64,
    mat_colors: HashMap<String, Color>,
    /// Visible texture tiles awaiting background decode: `(Image handle, guid ref)`.
    pending_thumbs: Vec<(Handle<Image>, String)>,
    /// Visible material tiles awaiting budgeted colour read: `(icon element, guid ref, shared color cell)`.
    pending_mats: Vec<(Element, String, Rc<std::cell::Cell<Color>>)>,
    crumbs_for: Option<(String, u64)>,
    folders_version: u64,
    selected_shown: String,
    /// The asset dimmed as cut, as it was shown (to update the class only on change).
    cut_shown: String,
    /// The same path for the folder tree: rows read it when they are bound.
    cut_tree: Rc<RefCell<String>>,
    /// The cut folder dimmed in the tree, as it was shown (rebinds the rows only on change).
    tree_cut_shown: String,
    pending_create: bool,
    pending_context: bool,
    pending_background: bool,
    context_path: String,
    rename_field: Option<Handle<TextField>>,
    renaming: String,
    drag_installed: bool,
    queue: Queue<EditorApp>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            filter: String::new(),
            tile_size: 84.0,
            folders: Rc::default(),
            tree: None,
            grid_scroll: None,
            grid: None,
            crumbs: None,
            search: None,
            items_key: None,
            items: Vec::new(),
            window_built: None,
            items_rev: 0,
            mat_colors_ver: u64::MAX,
            mat_colors: HashMap::new(),
            pending_thumbs: Vec::new(),
            pending_mats: Vec::new(),
            crumbs_for: None,
            folders_version: u64::MAX,
            selected_shown: String::new(),
            cut_shown: String::new(),
            cut_tree: Rc::default(),
            tree_cut_shown: String::new(),
            pending_create: false,
            pending_context: false,
            pending_background: false,
            context_path: String::new(),
            rename_field: None,
            renaming: String::new(),
            drag_installed: false,
            queue: Queue::default(),
        }
    }
}

/// The tile (or row) an element belongs to.
fn ancestor_with(e: Option<Element>, cls: &str) -> Option<Element> {
    let mut cur = e;
    while let Some(x) = cur {
        if x.has_class(cls) {
            return Some(x);
        }
        cur = x.parent();
    }
    None
}

fn user_str(e: Element, k: &str) -> String {
    e.user_value(k).and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}

fn file_name(p: &str) -> String {
    std::path::Path::new(p).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}
fn stem(p: &str) -> String {
    std::path::Path::new(p).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

fn folder_children(weak: &Weak<Engine>, folders: &RefCell<Folders>, parent: u64) -> Vec<u64> {
    let Some(e) = weak.upgrade() else { return Vec::new() };
    let Ok(db) = e.db().try_borrow() else { return Vec::new() };
    let mut f = folders.borrow_mut();
    if parent == 0 {
        let mut out = vec![f.id("Assets")];
        if db.find_by_path("Packages").is_some() {
            out.push(f.id("Packages"));
        }
        return out;
    }
    let Some(path) = f.path(parent) else { return Vec::new() };
    f.ensure_index(&db);
    let subs: Vec<String> = f.children_by_parent.get(&path).cloned().unwrap_or_default();
    subs.iter().map(|s| f.id(s)).collect()
}

impl EditorApp {
    /// The window content (called inside the Project dock window and the Content Drawer).
    pub fn draw_uitk_project(&mut self) {
        self.toolkit_window("Project", |f, a| a.build_uitk_project(f), Some(PROJECT_USS), 0.0, 0.0);
        if !self.workspace.project_uitk.drag_installed
            && let Some(host) = self.uitk_windows.get_mut("Project").and_then(|w| w.host_mut())
        {
            self.workspace.project_uitk.drag_installed = true;
            host.drag_source = Some(Box::new(|pressed: Element| -> Option<DragPayload> {
                let t = ancestor_with(Some(pressed), "proj-tile")?;
                let path = user_str(t, "path");
                let mut p = gui::Payload::asset(&path);
                p.label = file_name(&path);
                Some(p)
            }));
        }

        // Menus: toolkit menus recorded from the shared menu code (it includes script-registered items).
        if std::mem::take(&mut self.workspace.project_uitk.pending_create) {
            self.open_menu(|a| a.draw_project_plus_create_items(), None);
        }
        if std::mem::take(&mut self.workspace.project_uitk.pending_context) {
            let path = self.workspace.project_uitk.context_path.clone();
            self.open_menu(
                move |a| {
                    let mut delete_request = String::new();
                    let rec = a.db().find_by_path(&path).cloned();
                    if let Some(r) = rec {
                        a.draw_asset_context_items(&r, &mut delete_request);
                    }
                    if !delete_request.is_empty() {
                        a.request_delete_asset(&delete_request);
                    }
                },
                None,
            );
        }
        if std::mem::take(&mut self.workspace.project_uitk.pending_background) {
            self.open_menu(|a| a.draw_project_background_items(), None);
        }
        let typing = self.workspace.project_uitk.grid.and_then(|g| g.panel()).is_some_and(|p| p.wants_text_input());
        // The Content Drawer's window is not focused like a dock window: it takes the keys while it is open.
        let has_keys = gui::is_window_focused() || self.content_drawer_open();
        if has_keys && !typing && !self.selected_asset.is_empty() && self.renaming_asset.is_empty() {
            if gui::is_key_pressed(gui::function(2), false) {
                self.renaming_asset = self.selected_asset.clone();
                self.focus_rename = true;
            } else if gui::is_key_pressed(gui::Key::Delete, false) && !gui::want_text_input() {
                let path = self.selected_asset.clone();
                self.request_delete_asset(&path);
            }
        }
    }

    fn build_uitk_project(&mut self, f: &mut Form<EditorApp>) {
        let q = f.queue();
        self.workspace.project_uitk.queue = q.clone();
        let weak = Rc::downgrade(&self.engine);
        let folders = self.workspace.project_uitk.folders.clone();

        f.begin_box("proj-toolbar");
        f.btn("+ Create", |a| a.workspace.project_uitk.pending_create = true, "");
        let crumbs = f.begin_box("proj-crumbs");
        crumbs.set_name("crumbs");
        f.end();
        let search = f.add(TextField::new(""));
        search.set_name("search");
        search.add_class("proj-search");
        search.input().set_placeholder("Search");
        {
            let q = q.clone();
            search.register_callback(EventType::Change, move |e| {
                if e.target == Some(search.el()) {
                    let v = search.value();
                    q.push(move |a: &mut EditorApp| a.workspace.project_uitk.filter = v);
                }
            });
        }
        let size = f.add(Slider::new("", 48.0, 120.0));
        size.set_name("size");
        size.add_class("proj-size");
        size.set_value(self.workspace.project_uitk.tile_size, false);
        size.set_tooltip("Tile size");
        {
            let q = q.clone();
            size.register_callback(EventType::Change, move |e| {
                if e.target == Some(size.el()) {
                    let v = size.value();
                    q.push(move |a: &mut EditorApp| a.workspace.project_uitk.tile_size = v);
                }
            });
        }
        f.end();

        f.begin_box("proj-main");
        let tree = f.add(TreeView::new());
        tree.set_name("folders");
        tree.add_class("proj-folders");
        tree.set_item_height(theme::row_height());
        {
            let (weak, folders) = (weak.clone(), folders.clone());
            tree.set_children(move |parent| folder_children(&weak, &folders, parent));
        }
        {
            let folders = folders.clone();
            tree.set_parent_of(move |id| {
                let mut f = folders.borrow_mut();
                let Some(path) = f.path(id).filter(|_| id != 0) else { return 0 };
                let p = parent_of(&path);
                if p.is_empty() { 0 } else { f.id(&p) }
            });
        }
        tree.set_make_item(|| {
            let row = VisualElement::new();
            row.add_class("proj-folder");
            let icon = row.add(VisualElement::new());
            icon.add_class("proj-folder-icon");
            icon.set_generate_visual_content(|p, r| {
                icons::draw(p, r, icons::Id::Folder, project_asset_color(AssetType::Folder));
            });
            row.add(Label::new("")).add_class("proj-folder-name");
            let raw = row.el();
            row.register_callback(EventType::DragUpdated, move |_| {
                raw.add_class("proj-folder--drop");
                raw.schedule(move || raw.remove_class("proj-folder--drop"), 120, 0);
            });
            row.upcast()
        });
        {
            let (folders, cut) = (folders.clone(), self.workspace.project_uitk.cut_tree.clone());
            tree.set_bind_item(move |row, id, _| {
                let path = folders.borrow().path(id).unwrap_or_default();
                row.child_at(1).set_text(&file_name(&path));
                let on = !cut.borrow().is_empty() && *cut.borrow() == path;
                row.enable_class("proj-folder--cut", on);
                row.set_user_value("path", path);
            });
        }
        // A folder row is an asset like a tile: clicking it selects the folder, the right button opens the asset
        // menu (Copy, Cut, Paste, Rename, Delete) for it, as the tiles of the content area do.
        {
            let q = q.clone();
            tree.register_callback(EventType::PointerDown, move |e| {
                let Some(row) = ancestor_with(e.target, "proj-folder") else { return };
                if e.button != 0 && e.button != 1 {
                    return;
                }
                let path = user_str(row, "path");
                q.push(move |a: &mut EditorApp| {
                    a.selected_asset = path.clone();
                    a.current_folder = path;
                });
            });
        }
        {
            let q = q.clone();
            tree.register_callback(EventType::ContextClick, move |e| match ancestor_with(e.target, "proj-folder") {
                Some(row) => {
                    let path = user_str(row, "path");
                    q.push(move |a: &mut EditorApp| {
                        a.workspace.project_uitk.context_path = path;
                        a.workspace.project_uitk.pending_context = true;
                    });
                }
                None => q.push(|a: &mut EditorApp| a.workspace.project_uitk.pending_background = true),
            });
        }
        {
            let (folders, q) = (folders.clone(), q.clone());
            tree.set_on_selection_changed(move |ids| {
                if let Some(p) = ids.first().and_then(|&i| folders.borrow().path(i)).filter(|p| !p.is_empty()) {
                    q.push(move |a: &mut EditorApp| a.current_folder = p);
                }
            });
        }
        {
            let q = q.clone();
            tree.register_callback(EventType::DragPerform, move |e| {
                let Some(row) = ancestor_with(e.target, "proj-folder") else { return };
                if e.new_value.get("type").and_then(Json::as_str) != Some("asset") {
                    return;
                }
                row.remove_class("proj-folder--drop");
                let src = e.new_value.get("path").and_then(Json::as_str).unwrap_or("").to_string();
                let dst = user_str(row, "path");
                q.push(move |a: &mut EditorApp| {
                    a.move_asset_to_folder(&src, &dst);
                });
            });
        }

        let grid_scroll = f.add(ScrollView::new(ScrollMode::Vertical));
        grid_scroll.set_name("gridScroll");
        grid_scroll.add_class("proj-grid-scroll");
        let grid = grid_scroll.add(VisualElement::new()).el();
        grid.set_name("grid");
        grid.add_class("proj-grid");
        // Tiles: select, open, context menu, drop into folders.
        {
            let q = q.clone();
            grid_scroll.register_callback(EventType::PointerDown, move |e| {
                let (button, clicks) = (e.button, e.click_count);
                match ancestor_with(e.target, "proj-tile") {
                    None => {
                        if button == 0 {
                            q.push(|a: &mut EditorApp| a.selected_asset.clear());
                        }
                    }
                    Some(t) => {
                        let path = user_str(t, "path");
                        q.push(move |a: &mut EditorApp| {
                            if button == 0 || button == 1 {
                                a.selected_asset = path.clone();
                                a.selected = 0;
                            }
                            if button == 0 && clicks == 2 {
                                a.open_asset(&path);
                            }
                        });
                    }
                }
            });
        }
        {
            let q = q.clone();
            grid_scroll.register_callback(EventType::ContextClick, move |e| {
                match ancestor_with(e.target, "proj-tile") {
                    Some(t) => {
                        let path = user_str(t, "path");
                        q.push(move |a: &mut EditorApp| {
                            a.workspace.project_uitk.context_path = path;
                            a.workspace.project_uitk.pending_context = true;
                        });
                    }
                    None => q.push(|a: &mut EditorApp| a.workspace.project_uitk.pending_background = true),
                }
            });
        }
        grid_scroll.register_callback(EventType::DragUpdated, move |e| {
            let Some(t) = ancestor_with(e.target, "proj-tile") else { return };
            if t.user_value("folder").and_then(|v| v.as_bool()) != Some(true) {
                return;
            }
            t.add_class("proj-tile--drop");
            t.schedule(move || t.remove_class("proj-tile--drop"), 120, 0);
        });
        {
            let q = q.clone();
            grid_scroll.register_callback(EventType::DragPerform, move |e| {
                let Some(t) = ancestor_with(e.target, "proj-tile") else { return };
                if t.user_value("folder").and_then(|v| v.as_bool()) != Some(true)
                    || e.new_value.get("type").and_then(Json::as_str) != Some("asset")
                {
                    return;
                }
                t.remove_class("proj-tile--drop");
                let src = e.new_value.get("path").and_then(Json::as_str).unwrap_or("").to_string();
                let dst = user_str(t, "path");
                q.push(move |a: &mut EditorApp| {
                    a.move_asset_to_folder(&src, &dst);
                });
            });
        }
        f.end();
        f.on_sync(|a| a.sync_uitk_project());
        self.workspace.project_uitk.tree = Some(tree);
        self.workspace.project_uitk.grid_scroll = Some(grid_scroll);
        self.workspace.project_uitk.grid = Some(grid);
        self.workspace.project_uitk.crumbs = Some(crumbs);
        self.workspace.project_uitk.search = Some(search);
        self.workspace.project_uitk.items_key = None;
        self.workspace.project_uitk.window_built = None;
        self.workspace.project_uitk.crumbs_for = None;
        self.workspace.project_uitk.folders_version = u64::MAX;
    }

    /// Per frame before the panel is drawn: folder tree, breadcrumb, virtualised tiles, selection and rename.
    fn sync_uitk_project(&mut self) {
        let (Some(tree), Some(grid_scroll), Some(grid), Some(crumbs), Some(search)) = (
            self.workspace.project_uitk.tree,
            self.workspace.project_uitk.grid_scroll,
            self.workspace.project_uitk.grid,
            self.workspace.project_uitk.crumbs,
            self.workspace.project_uitk.search,
        ) else {
            return;
        };
        if !search.has_focus() && !search.input().has_focus() && search.value() != self.workspace.project_uitk.filter {
            search.set_value(&self.workspace.project_uitk.filter, false);
        }
        if tree.list().kind().fixed_item_height.get() != theme::row_height() {
            tree.set_item_height(theme::row_height());
        }
        let db_version = self.db().version();
        let folders = self.workspace.project_uitk.folders.clone();
        let db_changed = self.workspace.project_uitk.folders_version != db_version;
        if db_changed {
            self.workspace.project_uitk.folders_version = db_version;
            tree.rebuild();
        }
        let cur_id = folders.borrow_mut().id(&self.current_folder);
        if tree.selected_ids() != [cur_id] {
            tree.expand_to(cur_id);
            tree.set_selected_ids(&[cur_id], false);
            tree.scroll_to_id(cur_id);
        }

        // Breadcrumb.
        let crumbs_key = (self.current_folder.clone(), db_version);
        if self.workspace.project_uitk.crumbs_for.as_ref() != Some(&crumbs_key) {
            self.workspace.project_uitk.crumbs_for = Some(crumbs_key);
            crumbs.clear();
            let mut acc = String::new();
            for (i, part) in self.current_folder.split('/').filter(|p| !p.is_empty()).enumerate() {
                if !acc.is_empty() {
                    acc.push('/');
                }
                acc.push_str(part);
                if i > 0 {
                    crumbs.add(Label::new("/")).add_class("proj-sep");
                }
                let (target, q) = (acc.clone(), self.workspace.project_uitk.queue.clone());
                let b = crumbs.add(Button::with_click(part, move || {
                    let t = target.clone();
                    q.push(move |a: &mut EditorApp| a.current_folder = t);
                }));
                b.add_class("proj-crumb");
            }
        }

        // Refresh cached sorted item list when folder, filter, or asset database changed.
        let items_key = (self.current_folder.clone(), self.workspace.project_uitk.filter.clone(), db_version);
        if self.workspace.project_uitk.items_key.as_ref() != Some(&items_key) {
            self.workspace.project_uitk.items_key = Some(items_key);
            self.workspace.project_uitk.items_rev = self.workspace.project_uitk.items_rev.wrapping_add(1);
            let f = self.workspace.project_uitk.filter.to_ascii_lowercase();
            let mut items: Vec<AssetRecord> = self
                .db()
                .all()
                .iter()
                .filter(|r| r.path != "Assets" && r.path != "Packages" && parent_of(&r.path) == self.current_folder)
                .filter(|r| f.is_empty() || file_name(&r.path).to_ascii_lowercase().contains(&f))
                .cloned()
                .collect();
            items.sort_by(|a, b| b.is_folder.cmp(&a.is_folder).then_with(|| a.path.cmp(&b.path)));
            self.workspace.project_uitk.items = items;
            self.workspace.project_uitk.window_built = None;
            grid_scroll.set_scroll_offset(Vec2::new(0.0, 0.0));
        }
        if self.workspace.project_uitk.mat_colors_ver != db_version {
            self.workspace.project_uitk.mat_colors_ver = db_version;
            self.workspace.project_uitk.mat_colors.clear();
        }

        // Virtualised tile window: only construct UITK tiles for rows inside (or adjacent to) the scroll viewport.
        let tile = self.workspace.project_uitk.tile_size;
        let vp_rect = grid_scroll.viewport().layout();
        let vp_w = if vp_rect.w > 1.0 { vp_rect.w } else { 640.0 };
        let vp_h = if vp_rect.h > 1.0 { vp_rect.h } else { 480.0 };
        let cell_w = tile + 6.0;
        let row_h = tile + 22.0 + 6.0;
        let cols = ((vp_w - 12.0) / cell_w).floor().max(1.0) as usize;
        let n_items = self.workspace.project_uitk.items.len();
        let total_rows = n_items.div_ceil(cols);
        let (first_row, end_row) = if n_items <= 64 {
            (0, total_rows)
        } else {
            let scroll_y = grid_scroll.scroll_offset().y.max(0.0);
            let first = (scroll_y / row_h).floor().max(0.0) as usize;
            let vis = (vp_h / row_h).ceil().max(1.0) as usize + 2;
            let start = first.saturating_sub(1);
            let end = (start + vis + 2).min(total_rows);
            (start, end)
        };
        let first_idx = (first_row * cols).min(n_items);
        let end_idx = (end_row * cols).min(n_items);
        let win_key = (
            first_idx,
            end_idx,
            cols,
            tile.to_bits(),
            self.tools.version_control.badge_version,
            self.workspace.project_uitk.items_rev,
        );
        if self.workspace.project_uitk.window_built != Some(win_key) {
            self.workspace.project_uitk.window_built = Some(win_key);
            self.workspace.project_uitk.selected_shown.clear();
            self.workspace.project_uitk.cut_shown.clear();
            let top_h = first_row as f32 * row_h;
            let bot_h = total_rows.saturating_sub(end_row) as f32 * row_h;
            self.build_project_tiles(grid, tile, first_idx, end_idx, top_h, bot_h);
        }

        // Complete any pending asynchronous texture thumbnails and budgeted material swatch colours.
        self.pump_project_thumbnails();

        if self.workspace.project_uitk.selected_shown != self.selected_asset {
            self.workspace.project_uitk.selected_shown = self.selected_asset.clone();
            for t in grid.children() {
                if !t.has_class("proj-tile") {
                    continue;
                }
                let on = !self.selected_asset.is_empty() && user_str(t, "path") == self.selected_asset;
                t.enable_class("proj-tile--selected", on);
            }
        }
        // A cut asset stays in place until pasted; its tile is dimmed.
        if !self.cut_asset.is_empty() && self.db().find_by_path(&self.cut_asset).is_none() {
            self.cut_asset.clear();
        }
        if self.workspace.project_uitk.cut_shown != self.cut_asset {
            self.workspace.project_uitk.cut_shown = self.cut_asset.clone();
            for t in grid.children() {
                if !t.has_class("proj-tile") {
                    continue;
                }
                let on = !self.cut_asset.is_empty() && user_str(t, "path") == self.cut_asset;
                t.enable_class("proj-tile--cut", on);
            }
        }
        // The same for the folder tree: the rows read the path when they are bound, so rebind them on a change.
        if self.workspace.project_uitk.tree_cut_shown != self.cut_asset {
            self.workspace.project_uitk.tree_cut_shown = self.cut_asset.clone();
            *self.workspace.project_uitk.cut_tree.borrow_mut() = self.cut_asset.clone();
            tree.refresh_items();
        }

        // Rename in place (F2, context menu "Rename", new folders).
        if !self.renaming_asset.is_empty() && self.workspace.project_uitk.renaming != self.renaming_asset {
            self.start_project_rename(grid);
        }
    }

    fn pump_project_thumbnails(&mut self) {
        if !self.workspace.project_uitk.pending_thumbs.is_empty() {
            let db_rc = self.engine.db();
            let mut db = db_rc.borrow_mut();
            db.poll_background_loads();
            self.workspace.project_uitk.pending_thumbs.retain(|(img, gref)| {
                if !img.is_alive() {
                    return false;
                }
                if let Some(tex) = db.cached_texture(gref) {
                    img.set_texture(Some(tex));
                    return false;
                }
                db.has_pending_background_loads()
            });
        }
        if !self.workspace.project_uitk.pending_mats.is_empty() {
            const MAT_BUDGET_PER_FRAME: usize = 6;
            let mut loaded = 0usize;
            let mut pending = std::mem::take(&mut self.workspace.project_uitk.pending_mats);
            let mut remaining = Vec::new();
            for (icon, gref, cell) in pending.drain(..) {
                if !icon.is_alive() {
                    continue;
                }
                if let Some(&c) = self.workspace.project_uitk.mat_colors.get(&gref) {
                    cell.set(c);
                    icon.mark_dirty_repaint();
                    continue;
                }
                if loaded < MAT_BUDGET_PER_FRAME {
                    loaded += 1;
                    let c = if let Some(m) = self.db().load_material(&gref) {
                        Color::rgba(
                            m.color.r.clamp(0.0, 1.0),
                            m.color.g.clamp(0.0, 1.0),
                            m.color.b.clamp(0.0, 1.0),
                            1.0,
                        )
                    } else {
                        Color::rgba(0.0, 0.0, 0.0, 0.0)
                    };
                    self.workspace.project_uitk.mat_colors.insert(gref, c);
                    cell.set(c);
                    icon.mark_dirty_repaint();
                } else {
                    remaining.push((icon, gref, cell));
                }
            }
            self.workspace.project_uitk.pending_mats = remaining;
        }
    }

    fn build_project_tiles(
        &mut self,
        grid: Element,
        tile: f32,
        first_idx: usize,
        end_idx: usize,
        top_spacer_h: f32,
        bottom_spacer_h: f32,
    ) {
        grid.clear();
        self.workspace.project_uitk.pending_thumbs.clear();
        self.workspace.project_uitk.pending_mats.clear();
        if self.workspace.project_uitk.items.is_empty() {
            let text = if self.workspace.project_uitk.filter.is_empty() {
                "This folder is empty."
            } else {
                "No assets match the search."
            };
            grid.add(Label::new(text)).add_class("proj-empty");
            return;
        }
        if top_spacer_h > 0.5 {
            let sp = grid.add(VisualElement::new()).el();
            sp.set_picking_mode(PickingMode::Ignore);
            sp.set_inline_style(&format!("width: 100%; height: {}", crate::form::px(top_spacer_h)));
        }
        let items: Vec<AssetRecord> = self.workspace.project_uitk.items[first_idx..end_idx].to_vec();
        let size = format!("width: {}; height: {}", crate::form::px(tile), crate::form::px(tile + 22.0));
        for r in &items {
            let t = grid.add(VisualElement::new()).el();
            t.add_class("proj-tile");
            t.set_inline_style(&size);
            t.set_user_value("path", r.path.clone());
            t.set_user_value("folder", r.is_folder);
            t.set_tooltip(&r.path);
            let label = if r.is_folder { file_name(&r.path) } else { stem(&r.path) };
            let gref = r.guid.to_string();
            if r.asset_type == AssetType::Texture {
                let img = t.add(Image::new());
                img.add_class("proj-icon");
                // Never synchronously decode textures on folder open: use resident cache or queue background decode.
                let cached = self.db().cached_texture(&gref);
                if let Some(tex) = cached {
                    img.set_texture(Some(tex));
                } else {
                    self.db().request_texture(&gref);
                    self.workspace.project_uitk.pending_thumbs.push((img, gref.clone()));
                }
            } else {
                let icon = t.add(VisualElement::new()).el();
                icon.add_class("proj-icon");
                let (ty, folder) = (r.asset_type, r.is_folder);
                let col = project_asset_color(ty);
                let mat_cell = Rc::new(std::cell::Cell::new(Color::rgba(0.0, 0.0, 0.0, 0.0)));
                if ty == AssetType::Material {
                    if let Some(&c) = self.workspace.project_uitk.mat_colors.get(&gref) {
                        mat_cell.set(c);
                    } else {
                        self.workspace.project_uitk.pending_mats.push((icon, gref.clone(), mat_cell.clone()));
                    }
                }
                // The type's icon (a material shows its colour as a sphere once lazily loaded).
                icon.set_generate_visual_content(move |p, r0| {
                    let s = r0.w.min(r0.h) * if folder { 1.0 } else { 0.86 };
                    let r = Rect::new((r0.w - s) * 0.5, (r0.h - s).max(0.0), s, s); // on the label
                    let id = icons::for_asset(ty, folder);
                    icons::draw(p, r, id, if id == icons::Id::Material { mat_cell.get() } else { col });
                });
            }
            // Version-control badge.
            let vs = self.vcs_state_of(&r.path).filter(|s| *s != VcsState::Unchanged);
            let locked = self.tools.version_control.locks.contains_key(&r.path);
            if vs.is_some() || locked {
                let (glyph, bc) = if locked {
                    ("L", gui::rgba(220, 90, 90, 255))
                } else {
                    match vs {
                        Some(VcsState::Added) => ("+", gui::rgba(90, 200, 110, 255)),
                        Some(VcsState::Untracked) => ("?", gui::rgba(150, 150, 160, 255)),
                        Some(VcsState::Deleted) => ("-", gui::rgba(230, 80, 80, 255)),
                        Some(VcsState::Conflicted) => ("!", gui::rgba(230, 80, 220, 255)),
                        Some(VcsState::Renamed) => ("R", gui::rgba(110, 170, 240, 255)),
                        _ => ("M", gui::rgba(240, 170, 60, 255)),
                    }
                };
                let bc = gui::to_color(bc);
                let badge = t.add(VisualElement::new());
                badge.set_inline_style(&format!(
                    "position: absolute; left: {}; top: {}; width: 16px; height: 16px",
                    crate::form::px(tile - 18.0),
                    crate::form::px(tile - 18.0)
                ));
                badge.set_picking_mode(PickingMode::Ignore);
                badge.set_generate_visual_content(move |p, r| {
                    p.fill_rect(r, bc, Some(&[8.0; 4]));
                    let l =
                        uitk::layout_text(glyph, "", 11.0, p.pixel_ratio, 0.0, false, TextAnchor::UpperLeft, 0.0, 0.0);
                    p.text(
                        &l,
                        Vec2::new((r.w - l.width) * 0.5, (r.h - l.height) * 0.5),
                        Color::rgba(0.08, 0.08, 0.1, 1.0),
                    );
                });
            }
            t.add(Label::new(&label)).add_class("proj-label");
        }
        if bottom_spacer_h > 0.5 {
            let sp = grid.add(VisualElement::new()).el();
            sp.set_picking_mode(PickingMode::Ignore);
            sp.set_inline_style(&format!("width: 100%; height: {}", crate::form::px(bottom_spacer_h)));
        }
    }

    fn start_project_rename(&mut self, grid: Element) {
        if let Some(old) = self.workspace.project_uitk.rename_field.take() {
            old.remove();
        }
        let target = self.renaming_asset.clone();
        let Some(panel) = grid.panel() else { return };
        panel.update(0.0);
        // The name is edited on the tile; a folder picked in the tree has no tile (its contents are shown), so its
        // row is used instead.
        let tile = grid.children().into_iter().find(|t| user_str(*t, "path") == target).or_else(|| {
            let tree = self.workspace.project_uitk.tree?;
            tree.query("", "proj-folder", "").into_iter().find(|r| user_str(*r, "path") == target)
        });
        let Some(tile) = tile else {
            self.renaming_asset.clear();
            return;
        };
        let wb = tile.world_bound();
        let field = new_rename_field();
        field.set_inline_style(&format!(
            "left: {}; top: {}; width: {}",
            crate::form::px(wb.x - 6.0),
            crate::form::px(wb.bottom() - 22.0),
            crate::form::px(wb.w + 12.0)
        ));
        // Tiles carry the flag; a tree row is always a folder.
        let folder = tile
            .user_value("folder")
            .and_then(|v| v.as_bool())
            .or_else(|| self.db().find_by_path(&target).map(|r| r.is_folder))
            .unwrap_or(false);
        let raw = panel.overlay().hierarchy_add(field);
        raw.set_value(&if folder { file_name(&target) } else { stem(&target) }, false);
        let q = self.workspace.project_uitk.queue.clone();
        let done = Rc::new(std::cell::Cell::new(false));
        let t2 = target.clone();
        raw.input().set_on_commit(move || {
            if done.replace(true) {
                return;
            }
            let v = raw.value();
            let target = t2.clone();
            q.push(move |a: &mut EditorApp| {
                if a.workspace.project_uitk.rename_field != Some(raw) {
                    return;
                }
                a.rename_asset(&target, &v);
                a.renaming_asset.clear();
                a.workspace.project_uitk.renaming.clear();
                a.workspace.project_uitk.rename_field = None;
                raw.remove();
            });
        });
        raw.input().focus();
        raw.input().select_all();
        self.workspace.project_uitk.rename_field = Some(raw);
        self.workspace.project_uitk.renaming = target;
    }
}

fn new_rename_field() -> Owned<TextField> {
    let field = TextField::new("");
    field.add_class("proj-rename");
    field
}
