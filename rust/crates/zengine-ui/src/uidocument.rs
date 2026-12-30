//! UI Toolkit in games (C++ UIDocument.h / UIDocument.cpp `UIDocumentSystem`): every enabled `UIDocument`
//! component gets a [`Panel`] showing its UXML document (plus an optional extra USS), scaled like Unity's
//! PanelSettings, drawn over the canvases into the UI draw data and driven by mouse and keyboard.
//!
//! [`crate::UiSystem`] owns the system and calls it where the C++ `UISystem` did: documents are built after the
//! canvases and take the pointer first.
//!
//! The C++ panels loaded textures and fonts through the asset database singleton while painting. Here the
//! texture loader and the font resolver only answer from caches and note what they missed; `build` loads the
//! misses with the asset database it is given and lays out / paints again, so the first frame is complete.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::Instant;

use zengine_assets::UiDrawData;
use zengine_assets::{AssetDatabase, Texture};
use zengine_core::ObjectId;
use zengine_math::Vec2;
use zengine_platform::{input, keys, window};
use zengine_scene::Scene;
use zengine_scene::components::UIDocument;

use crate::font::FontLibrary;
use crate::uitk::{
    DrawList, Element, Key, Panel, PanelInner, PickingMode, StyleSheet, VisualTreeAsset, default_theme,
    load_style_sheet, modifiers, set_font_resolver,
};

// ------------------------------------------------------------------ fonts

#[derive(Default)]
struct FontRefs {
    resolved: HashMap<String, Option<PathBuf>>,
    pending: Vec<String>,
}

thread_local! {
    static FONT_REFS: RefCell<FontRefs> = RefCell::new(FontRefs::default());
    static RESOLVER_INSTALLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Installs the UI Toolkit font resolver backed by the asset database (C++ `FontLibrary::Load` asked the
/// database singleton). The resolver answers from a cache; references it has not seen yet fall back to the
/// default font and are resolved by the next [`resolve_asset_fonts`] (which [`UiDocumentSystem::build`] calls).
/// A font reference is an asset GUID or a project path.
pub fn install_asset_font_resolver() {
    RESOLVER_INSTALLED.with(|i| i.set(true));
    set_font_resolver(Some(Rc::new(|r: &str| {
        FONT_REFS.with(|f| {
            let mut f = f.borrow_mut();
            if let Some(p) = f.resolved.get(r) {
                return p.clone();
            }
            if !f.pending.iter().any(|x| x == r) {
                f.pending.push(r.to_owned());
            }
            None
        })
    })));
}

/// Resolves the font references the resolver missed. Returns true when one of them names an existing file
/// (text laid out with the fallback font should be measured again).
pub fn resolve_asset_fonts(db: &AssetDatabase) -> bool {
    let pending = FONT_REFS.with(|f| std::mem::take(&mut f.borrow_mut().pending));
    let mut any = false;
    for r in pending {
        let mut rel = db.path_from_ref(&r);
        if rel.is_empty() {
            rel = r.clone(); // a project path ("Assets/Fonts/x.ttf")
        }
        let abs = db.absolute_path(&rel);
        let file = (!rel.is_empty() && abs.is_file()).then_some(abs);
        any |= file.is_some();
        FONT_REFS.with(|f| f.borrow_mut().resolved.insert(r, file));
    }
    if any {
        FontLibrary::bump_generation();
    }
    any
}

/// Forgets resolved font references (assets moved or the project changed).
pub fn clear_asset_fonts() {
    FONT_REFS.with(|f| *f.borrow_mut() = FontRefs::default());
    FontLibrary::bump_generation();
}

fn mark_layout_dirty(e: Element) {
    e.mark_dirty_layout();
    for c in e.children() {
        mark_layout_dirty(c);
    }
}

// ------------------------------------------------------------------ documents

type TextureCache = Rc<RefCell<HashMap<String, Option<Arc<Texture>>>>>;

struct Doc {
    /// Identity of the component's data (C++ compared the component pointer): a new component, or the scene
    /// rebuilt when play mode ended, gets a fresh panel.
    comp: usize,
    sorting_order: i32,
    panel: Panel,
    tree: Option<Rc<VisualTreeAsset>>,
    sheet: Option<Rc<StyleSheet>>,
    tree_ref: String,
    sheet_ref: String,
    theme: i32,
    scale: f32,
    textures: TextureCache,
    /// Texture paths the panel asked for that are not in `textures` yet.
    wanted: Rc<RefCell<Vec<String>>>,
    hovered: bool,
    /// Linear UI draw data from the last paint of this document (reused while `!panel.needs_repaint()`).
    cached: UiDrawData,
    painted: bool,
    /// Last `AssetDatabase::version` and `stamp_epoch` checked for UXML/USS reloads (avoids per-frame OS `stat`).
    checked_db_version: u64,
    checked_db_epoch: u64,
}

impl Doc {
    fn new(comp: usize, name: &str) -> Doc {
        let panel = Panel::new(false);
        *panel.debug_name.borrow_mut() = format!("UIDocument: {name}");
        panel.root().set_picking_mode(PickingMode::Ignore);
        let textures: TextureCache = Rc::default();
        let wanted: Rc<RefCell<Vec<String>>> = Rc::default();
        {
            let (textures, wanted) = (textures.clone(), wanted.clone());
            panel.set_load_texture(move |path| {
                if let Some(t) = textures.borrow().get(path) {
                    return t.clone();
                }
                let mut w = wanted.borrow_mut();
                if !w.iter().any(|x| x == path) {
                    w.push(path.to_owned());
                }
                None
            });
        }
        panel.set_get_clipboard(window::clipboard_text);
        panel.set_set_clipboard(window::set_clipboard_text);
        Doc {
            comp,
            sorting_order: 0,
            panel,
            tree: None,
            sheet: None,
            tree_ref: String::new(),
            sheet_ref: String::new(),
            theme: -1,
            scale: 1.0,
            textures,
            wanted,
            hovered: false,
            cached: UiDrawData::default(),
            painted: false,
            checked_db_version: u64::MAX,
            checked_db_epoch: u64::MAX,
        }
    }

    /// Loads the textures the panel asked for. Returns true when one was found.
    fn load_wanted(&self, db: &mut AssetDatabase) -> bool {
        let wanted = std::mem::take(&mut *self.wanted.borrow_mut());
        let mut any = false;
        for path in wanted {
            let r = if path.starts_with("builtin:") { path.clone() } else { db.ref_from_path(&path) };
            let t = if r.is_empty() { None } else { db.load_texture(&r) };
            any |= t.is_some();
            self.textures.borrow_mut().insert(path, t);
        }
        any
    }
}

thread_local! {
    /// UIDocument component -> its panel, for callers that cannot borrow the system (the C# bridge: element
    /// callbacks run while the engine's UI is updating).
    static DOCUMENT_PANELS: RefCell<HashMap<ObjectId, Weak<PanelInner>>> = RefCell::new(HashMap::new());
}

/// The root element of a UIDocument component's panel on this thread (C++ `PanelFor(id)->Root()`); None until
/// the document was built.
pub fn document_root(document_component: ObjectId) -> Option<Element> {
    DOCUMENT_PANELS.with(|m| m.borrow().get(&document_component).and_then(Weak::upgrade)).map(|p| p.root())
}

impl Drop for Doc {
    fn drop(&mut self) {
        let _ = DOCUMENT_PANELS.try_with(|m| {
            m.borrow_mut().retain(|_, w| w.upgrade().is_some_and(|p| !self.panel.is(&p)));
        });
    }
}

fn same_rc<T>(a: &Option<Rc<T>>, b: &Option<Rc<T>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => Rc::ptr_eq(a, b),
        _ => false,
    }
}

fn append_ui_draw_data(src: &UiDrawData, dst: &mut UiDrawData) {
    if src.batches.is_empty() {
        return;
    }
    let src_indexed = !src.indices.is_empty();
    let dst_indexed = !dst.indices.is_empty();
    if src_indexed && !dst_indexed && !dst.vertices.is_empty() {
        // Prior non-indexed Canvas UI batches exist in `dst`: backfill identity indices once so both coexist.
        dst.indices.extend(0..dst.vertices.len() as u32);
    }
    let base_v = dst.vertices.len() as u32;
    dst.vertices.extend_from_slice(&src.vertices);
    let base_idx = if src_indexed {
        let start = dst.indices.len() as u32;
        dst.indices.reserve(src.indices.len());
        dst.indices.extend(src.indices.iter().map(|&i| base_v + i));
        start
    } else if dst_indexed {
        let start = dst.indices.len() as u32;
        dst.indices.extend(base_v..base_v + src.vertices.len() as u32);
        start
    } else {
        base_v
    };
    dst.batches.reserve(src.batches.len());
    for b in &src.batches {
        dst.batches.push(zengine_assets::UiBatch {
            first: base_idx + b.first,
            count: b.count,
            texture: b.texture.clone(),
            view: b.view.clone(),
            clip: b.clip,
        });
    }
}

/// Input of one frame, copied out of the global input state so no lock is held while panels run callbacks.
struct FrameInput {
    mods: u32,
    pressed: [bool; 3],
    released: [bool; 3],
    wheel: f32,
    keys: Vec<zengine_platform::Key>,
    chars: Vec<char>,
}

const KEYS: [zengine_platform::Key; 21] = [
    keys::Key::Tab,
    keys::Key::Left,
    keys::Key::Right,
    keys::Key::Up,
    keys::Key::Down,
    keys::Key::Home,
    keys::Key::End,
    keys::Key::PageUp,
    keys::Key::PageDown,
    keys::Key::Backspace,
    keys::Key::Delete,
    keys::Key::Enter,
    keys::Key::Escape,
    keys::Key::Space,
    keys::Key::A,
    keys::Key::C,
    keys::Key::V,
    keys::Key::X,
    keys::Key::Z,
    keys::Key::Y,
    keys::Key::F2,
];

impl FrameInput {
    fn read() -> FrameInput {
        let i = input::input();
        let mut mods = 0;
        if i.is_key_down(keys::Key::Shift) {
            mods |= modifiers::SHIFT;
        }
        if i.is_key_down(keys::Key::Control) {
            mods |= modifiers::CTRL;
        }
        if i.is_key_down(keys::Key::Alt) {
            mods |= modifiers::ALT;
        }
        FrameInput {
            mods,
            pressed: [0, 1, 2].map(|b| i.mouse_pressed(b)),
            released: [0, 1, 2].map(|b| i.mouse_released(b)),
            wheel: i.wheel(),
            keys: KEYS.iter().copied().filter(|&k| i.is_key_pressed(k)).collect(),
            chars: i.chars().to_vec(),
        }
    }
}

/// UI Toolkit documents of a scene (C++ `UIDocumentSystem`).
#[derive(Default)]
pub struct UiDocumentSystem {
    docs: BTreeMap<ObjectId, Doc>,
    pressed: ObjectId,
    focused: ObjectId,
    last_time: Option<Instant>,
    list: DrawList,
    /// Documents of the last `sync`, in draw order (lowest sorting order first).
    draw_order: Vec<ObjectId>,
    size: (i32, i32),
}

impl UiDocumentSystem {
    pub fn new() -> Self {
        Self::default()
    }

    fn ensure(&mut self, scene: &Scene, db: &AssetDatabase, cid: ObjectId) -> Option<&mut Doc> {
        let entry = scene.component(cid)?;
        let d = entry.data.downcast_ref::<UIDocument>()?;
        let comp = d as *const UIDocument as usize;
        if self.docs.get(&cid).is_none_or(|doc| doc.comp != comp) {
            let name = scene.get(entry.owner).map_or("?", |g| g.name.as_str());
            let doc = Doc::new(comp, name);
            let panel = Rc::downgrade(doc.panel.inner());
            self.docs.insert(cid, doc);
            DOCUMENT_PANELS.with(|m| m.borrow_mut().insert(cid, panel));
        }
        let doc = self.docs.get_mut(&cid)?;
        doc.sorting_order = d.sorting_order;
        if doc.theme != d.theme {
            doc.theme = d.theme;
            doc.panel.clear_theme_sheets();
            doc.panel.add_theme_sheet(default_theme(if d.theme == 1 { "dark" } else { "runtime" }));
            doc.painted = false;
        }
        // (Re)load the document only when its references or the AssetDatabase version/stamp epoch changed
        // (avoids per-frame OS `stat` calls on UXML/USS files).
        let refs_changed = d.source_asset != doc.tree_ref || d.style_sheet != doc.sheet_ref;
        let db_changed = doc.checked_db_version != db.version() || doc.checked_db_epoch != db.stamp_epoch();
        if refs_changed || db_changed {
            doc.checked_db_version = db.version();
            doc.checked_db_epoch = db.stamp_epoch();
            let tree_path = db.path_from_ref(&d.source_asset);
            let sheet_path = db.path_from_ref(&d.style_sheet);
            let tree = if tree_path.is_empty() { None } else { VisualTreeAsset::load(db, &tree_path) };
            let sheet = if sheet_path.is_empty() { None } else { load_style_sheet(db, &sheet_path) };
            if !same_rc(&tree, &doc.tree) || !same_rc(&sheet, &doc.sheet) || refs_changed {
                doc.tree = tree.clone();
                doc.sheet = sheet.clone();
                doc.tree_ref = d.source_asset.clone();
                doc.sheet_ref = d.style_sheet.clone();
                doc.painted = false;
                let root = doc.panel.root();
                root.clear();
                for s in root.style_sheets() {
                    root.remove_style_sheet(&s);
                }
                if let Some(s) = sheet {
                    root.add_style_sheet(s);
                }
                if let Some(t) = tree {
                    t.clone_tree(Some(db), root);
                }
            }
        }
        Some(doc)
    }

    /// Updates every document for a `width` x `height` target and appends its geometry to `out`
    /// ([`Self::sync`] + [`Self::update_panels`] + [`Self::paint`]).
    pub fn build(&mut self, scene: &Scene, db: &mut AssetDatabase, width: i32, height: i32, out: &mut UiDrawData) {
        self.sync(scene, db, width, height);
        self.update_panels();
        self.paint(db, out);
    }

    /// Creates, reloads and forgets panels to match the scene's enabled documents and sizes them for a
    /// `width` x `height` target. Runs no element callbacks.
    pub fn sync(&mut self, scene: &Scene, db: &AssetDatabase, width: i32, height: i32) {
        if !RESOLVER_INSTALLED.with(|i| i.get()) {
            install_asset_font_resolver();
        }
        self.size = (width, height);
        // Keep only active documents. Looking them up directly avoids a linear scan of the
        // new list for each old panel, and the draw order doubles as the input order.
        self.docs.retain(|&id, doc| {
            scene.component(id).is_some_and(|e| {
                e.enabled
                    && scene.active_in_hierarchy(e.owner)
                    && e.data.downcast_ref::<UIDocument>().is_some_and(|d| d as *const UIDocument as usize == doc.comp)
            })
        });
        self.draw_order.clear();
        for &cid in scene.view::<UIDocument>().iter() {
            let Some(e) = scene.component(cid) else { continue };
            if !e.enabled || !scene.active_in_hierarchy(e.owner) {
                continue;
            }
            let Some(d) = e.data.downcast_ref::<UIDocument>() else { continue };
            let mut scale = d.scale_factor.max(0.01);
            if d.scale_mode == 1 && d.reference_resolution.x > 0.0 && d.reference_resolution.y > 0.0 {
                let lw = (width.max(1) as f32 / d.reference_resolution.x).log2();
                let lh = (height.max(1) as f32 / d.reference_resolution.y).log2();
                scale = 2f32.powf(lw + (lh - lw) * d.match_.clamp(0.0, 1.0));
            }
            let Some(doc) = self.ensure(scene, db, cid) else { continue };
            if doc.scale != scale {
                doc.scale = scale;
                doc.painted = false;
                doc.panel.request_repaint();
            }
            let p = &doc.panel;
            p.scale.set(scale);
            let logical = Vec2::new(width as f32 / scale, height as f32 / scale);
            if logical.x != p.size().x || logical.y != p.size().y {
                p.set_size(logical.x, logical.y);
            }
            self.draw_order.push(cid);
        }
        self.draw_order.sort_by_key(|id| self.docs[id].sorting_order);
    }

    /// Advances the panels of the last [`Self::sync`] by the wall time since the previous call (styles, layout,
    /// transitions, scheduled items: this is where element callbacks run).
    pub fn update_panels(&mut self) {
        let now = Instant::now();
        let dt = self.last_time.map_or(0.0, |t| now.duration_since(t).as_secs_f64().min(0.25) as f32);
        self.last_time = Some(now);
        for id in &self.draw_order {
            if let Some(d) = self.docs.get(id) {
                d.panel.update(dt);
            }
        }
    }

    /// Paints the panels of the last [`Self::sync`] in draw order and appends their geometry to `out` (linear
    /// colour). Panels whose picture did not change reuse their cached draw data instead of repainting; fonts
    /// and textures a panel met for the first time are loaded and the panel is painted again.
    pub fn paint(&mut self, db: &mut AssetDatabase, out: &mut UiDrawData) {
        if out.width == 0 {
            out.width = self.size.0.max(0) as u32;
            out.height = self.size.1.max(0) as u32;
        }
        // Fonts missed during `update_panels` (e.g. text measurement) are resolved before reusing cached frames.
        let mut fonts_resolved = resolve_asset_fonts(db);
        if fonts_resolved {
            for id in &self.draw_order {
                if let Some(doc) = self.docs.get_mut(id) {
                    mark_layout_dirty(doc.panel.root());
                    mark_layout_dirty(doc.panel.overlay());
                    doc.panel.update(0.0);
                    doc.painted = false;
                }
            }
            fonts_resolved = false;
        }
        let mut dl = std::mem::take(&mut self.list);
        for idx in 0..self.draw_order.len() {
            let id = self.draw_order[idx];
            let Some(doc) = self.docs.get_mut(&id) else { continue };
            if fonts_resolved {
                mark_layout_dirty(doc.panel.root());
                mark_layout_dirty(doc.panel.overlay());
                doc.panel.update(0.0);
                doc.painted = false;
            }
            let live = doc.panel.has_live_content();
            let repaint = !doc.painted || doc.panel.needs_repaint() || live;
            if repaint {
                let p = &doc.panel;
                p.paint(&mut dl);
                let fonts = resolve_asset_fonts(db);
                let textures = doc.load_wanted(db);
                if fonts {
                    fonts_resolved = true;
                    mark_layout_dirty(p.root());
                    mark_layout_dirty(p.overlay());
                    p.update(0.0);
                }
                if fonts || textures {
                    p.paint(&mut dl);
                }
                if live {
                    // Live-content panels repaint every frame: append directly into `out` without caching a copy.
                    doc.painted = false;
                    dl.append_to(out, true);
                    continue;
                }
                doc.cached.vertices.clear();
                doc.cached.indices.clear();
                doc.cached.batches.clear();
                dl.append_to(&mut doc.cached, true);
                doc.painted = true;
            }
            append_ui_draw_data(&doc.cached, out);
        }
        self.list = dl;
    }

    /// Mouse (target pixels), buttons, wheel and keyboard from the global input state. Returns true when the
    /// pointer is over a document element.
    pub fn update(&mut self, mouse: Vec2, enabled: bool) -> bool {
        if self.docs.is_empty() {
            return false;
        }
        // Pick in reverse paint order, including ties in sorting_order.
        if !enabled {
            for id in self.draw_order.iter().rev() {
                let Some(d) = self.docs.get_mut(id) else { continue };
                if d.hovered {
                    d.panel.pointer_left_panel();
                    d.hovered = false;
                }
            }
            return false;
        }
        let inp = FrameInput::read();
        let mods = inp.mods;
        let at = |d: &Doc| Vec2::new(mouse.x / d.scale, mouse.y / d.scale);
        // The topmost document with an element under the pointer (or the one holding the pointer) gets mouse input.
        let mut target = (self.pressed != 0 && self.docs.contains_key(&self.pressed)).then_some(self.pressed);
        if target.is_none() {
            target = self.draw_order.iter().rev().copied().find(|id| {
                let d = &self.docs[id];
                d.panel.pick(at(d)).is_some()
            });
        }
        for id in self.draw_order.iter().rev() {
            let Some(d) = self.docs.get_mut(id) else { continue };
            if Some(*id) == target {
                d.panel.pointer_move(at(d), mods);
                d.hovered = true;
            } else if d.hovered {
                d.panel.pointer_left_panel();
                d.hovered = false;
            }
        }
        if let Some(t) = target {
            for b in 0..3 {
                let Some(d) = self.docs.get(&t) else { break };
                let p = at(d);
                if inp.pressed[b] {
                    d.panel.pointer_down(p, b as i32, 1, mods);
                    self.pressed = t;
                    self.focused = if d.panel.focused().is_some() { t } else { 0 };
                }
                if inp.released[b] {
                    d.panel.pointer_up(p, b as i32, mods);
                    self.pressed = 0;
                }
            }
            if inp.wheel != 0.0
                && let Some(d) = self.docs.get(&t)
            {
                d.panel.wheel(at(d), Vec2::new(0.0, -inp.wheel), mods);
            }
        } else {
            if inp.pressed.contains(&true)
                && self.focused != 0
                && let Some(d) = self.docs.get(&self.focused)
            {
                d.panel.set_focus(None);
                self.focused = 0;
            }
            if inp.released[0] {
                self.pressed = 0;
            }
        }
        // Keyboard to the document with a focused element.
        if self.focused != 0
            && let Some(d) = self.docs.get(&self.focused)
        {
            if d.panel.focused().is_none() {
                self.focused = 0;
            } else {
                for &key in &inp.keys {
                    d.panel.key_down(Key::from_platform(key), mods);
                }
                if d.panel.wants_text_input() {
                    for &ch in &inp.chars {
                        d.panel.text_input(ch as u32);
                    }
                }
            }
        }
        target.is_some()
    }

    pub fn reset(&mut self) {
        self.docs.clear();
        self.draw_order.clear();
        self.pressed = 0;
        self.focused = 0;
    }

    /// The panel of a UIDocument component (C++ `PanelFor`); None until the document was built.
    pub fn panel_for(&self, document_component: ObjectId) -> Option<&Panel> {
        self.docs.get(&document_component).map(|d| &d.panel)
    }

    pub fn has_keyboard_focus(&self) -> bool {
        self.docs.get(&self.focused).is_some_and(|d| d.panel.focused().is_some())
    }

    /// Component ids of the documents built so far, in no particular order.
    pub fn documents(&self) -> impl Iterator<Item = ObjectId> + '_ {
        self.docs.keys().copied()
    }
}
