//! C# editor extensions (C++ `EditorScripting.cpp`, FR-EXT-01/05, FR-UI-06): the editor API of managed code
//! ("editor.*" engine calls), `[MenuItem]` entries in the main and context menus with shortcuts and validation,
//! EditorWindow instances drawn as dockable windows (UI Toolkit roots with an immediate-mode container running OnGUI),
//! the immediate-mode GUI backend of GUILayout / EditorGUILayout (GuiOp, through [`imtk::call`]), custom inspectors,
//! scene GUI and handles ([`handles`]), gizmos, `[EditorTool]` classes, `[SettingsProvider]` pages and `[Shortcut]`
//! commands, script window persistence and `--execute-method`.
//!
//! Managed code calls the editor while the editor itself is in the middle of a frame (`&mut EditorApp` is borrowed
//! by whatever made the script call). The bridge hooks therefore never touch the `EditorApp`: queries read a mirror
//! of the editor state (selection, tool, flags) refreshed before the editor calls scripts and at every script
//! window update, and changes update the mirror and are queued with [`zengine_editor_core::app::defer`] (applied at the next safe
//! point of the frame; the C++ editor applied them at once). Engine services (assets, play state) are used
//! directly.

pub mod handles;

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{CStr, c_char};
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::rc::Rc;
use std::time::Instant;

use serde_json::json;
use zengine_core::{Json, ObjectId, log_error, log_info};
use zengine_engine::bridge::{self, EditorHooks};
use zengine_engine::{Engine, PlayState};
use zengine_math::Vec2;
use zengine_scene::components::ScriptComponent;
use zengine_ui::uitk::Element;

use zengine_editor_core::app::{EditorApp, SceneFx, SnapSettings, Tool};
use zengine_editor_core::form::Form;
use zengine_editor_core::gui;
use zengine_editor_core::host::{ImmediateGui, LeakOnExit, UiHost};
use zengine_editor_core::imtk;
use zengine_editor_core::menu;
use zengine_editor_core::platform;
use zengine_editor_core::shortcuts::KeyCombo;

pub use zengine_editor_core::panels::editor_scripting::{
    CanvasInput, CustomTool, GizmoCategories, HandleCanvas, HandleDraw, RecordingCanvas, ScriptWindow, State,
};

// ------------------------------------------------------------------ per-thread state of the bridge hooks

/// What the "editor.*" services read (refreshed by [`EditorApp::sync_service_mirror`]).
struct Mirror {
    selected: ObjectId,
    extra: Vec<ObjectId>,
    selected_asset: String,
    /// The `[EditorTool]` class when the custom tool is active, else "".
    custom_tool: String,
    /// Batch, automation, ephemeral or windowless run: dialogs answer by themselves.
    quiet: bool,
    batch: bool,
    start: Instant,
    /// EditorUtility.DisplayProgressBar (< 0: hidden).
    progress: f32,
    progress_text: String,
}

/// UI Toolkit panels of script windows (EditorWindow.rootVisualElement), by window id.
#[derive(Default)]
struct WindowPanels {
    generation: i32,
    hosts: HashMap<i32, Rc<RefCell<UiHost>>>,
    roots: HashMap<i32, Element>,
    titles: HashMap<i32, String>,
}

#[derive(Default)]
struct PassState {
    /// Where GUI passes build (C++ `imtk::g_into`).
    into: Option<Element>,
    /// A pass opened by `begin_gui_pass` is open.
    open: bool,
    focused: bool,
    hovered: bool,
}

thread_local! {
    static MIRROR: RefCell<Mirror> = RefCell::new(Mirror {
        selected: 0,
        extra: Vec::new(),
        selected_asset: String::new(),
        custom_tool: String::new(),
        quiet: true,
        batch: false,
        start: Instant::now(),
        progress: -1.0,
        progress_text: String::new(),
    });
    static WINDOWS: RefCell<LeakOnExit<WindowPanels>> = RefCell::new(LeakOnExit(Some(WindowPanels::default())));
    /// The "windowGUI" command of the script window being drawn (C++ `scriptWindowCmd_`).
    static WINDOW_CMD: RefCell<Json> = const { RefCell::new(Json::Null) };
    static PASS: RefCell<PassState> = RefCell::new(PassState::default());
}

fn with_windows<R>(f: impl FnOnce(&mut WindowPanels) -> R) -> R {
    WINDOWS.with(|w| f(w.borrow_mut().0.get_or_insert_with(WindowPanels::default)))
}

/// Opens the GUI pass of script code (OnGUI, OnInspectorGUI, settings pages) in the element given to
/// [`run_toolkit_gui`]; inside an open pass (an inspector) the calls go to that pass.
pub fn begin_gui_pass() {
    let (into, focused, hovered) = PASS.with(|p| {
        let p = p.borrow();
        (p.into, p.focused, p.hovered)
    });
    if let Some(into) = into
        && !imtk::active_pass()
    {
        imtk::begin(into, false);
        imtk::set_window_state(focused, hovered);
        PASS.with(|p| p.borrow_mut().open = true);
    }
}

/// Closes the pass of [`begin_gui_pass`] (whatever a script left open goes with it).
pub fn end_gui_pass() {
    if PASS.with(|p| std::mem::replace(&mut p.borrow_mut().open, false)) {
        imtk::end();
    }
}

/// Runs `pass` (code that makes GUI passes: OnGUI, OnInspectorGUI, settings pages) so that it builds UI Toolkit
/// elements in `into` (C++ `RunToolkitGui`).
pub fn run_toolkit_gui(into: Element, pass: impl FnOnce()) {
    let saved = PASS.with(|p| p.borrow_mut().into.replace(into));
    pass();
    PASS.with(|p| p.borrow_mut().into = saved);
}

/// The UI Toolkit root of a script window (EditorWindow.rootVisualElement), made on first use: a panel whose first
/// child is the immediate-mode container OnGUI builds into.
pub fn script_window_root(id: i32) -> Element {
    let generation = Engine::current().map_or(0, |e| e.scripts().code_generation());
    // Code reloads recreate the windows (and their managed callbacks): drop the old panels.
    let dropped = with_windows(|w| {
        if w.generation != generation {
            w.generation = generation;
            w.roots.clear();
            std::mem::take(&mut w.hosts)
        } else {
            HashMap::new()
        }
    });
    drop(dropped);
    if let Some(r) = with_windows(|w| w.roots.get(&id).copied()) {
        return r;
    }
    let title = with_windows(|w| w.titles.get(&id).cloned()).unwrap_or_else(|| "Script Window".into());
    let host = UiHost::new(&title);
    let root = host.root();
    root.add_class("ed-window");
    let panel_root = root;
    let g = root.add(ImmediateGui::new(Some(Rc::new(move |me: Element| {
        let cmd = WINDOW_CMD.with(|c| c.borrow().clone());
        if cmd.is_null() {
            return;
        }
        let focused = panel_root.panel().is_some_and(|p| p.focused().is_some())
            || cmd.get("focused").and_then(Json::as_bool).unwrap_or(false);
        PASS.with(|p| p.borrow_mut().focused = focused);
        let Some(e) = Engine::current() else { return };
        run_toolkit_gui(me, || {
            begin_gui_pass();
            e.scripts().call(&cmd);
            end_gui_pass();
        });
    }))));
    g.set_name("imgui");
    g.set_inline_style("padding: 4px 6px 0 6px; flex-shrink: 0");
    with_windows(|w| {
        w.hosts.insert(id, Rc::new(RefCell::new(host)));
        w.roots.insert(id, root);
    });
    root
}

/// EditorUtility.DisplayProgressBar state: (progress, text); progress < 0 when hidden.
pub fn script_progress() -> (f32, String) {
    MIRROR.with(|m| {
        let m = m.borrow();
        (m.progress, m.progress_text.clone())
    })
}

// ------------------------------------------------------------------ the GUI hook (GuiOp)

/// Floats a GuiOp writes back (the managed output span is sized for its op).
fn gui_out_len(op: i32, count: usize) -> usize {
    match op {
        imtk::op::VECTOR => count.clamp(1, 4),
        imtk::op::COLOR | imtk::op::WINDOW_INFO => 4,
        imtk::op::BEGIN_SCROLL => 2,
        _ => 1,
    }
}

/// `NativeApi::editor_gui` of the editor (C++ `GuiCall`).
///
/// # Safety
/// Called by managed code: strings are NUL-terminated or null, `input` holds `count` floats, `out` holds the floats
/// of the op's result, `sbuf` holds `scap` bytes.
#[allow(clippy::too_many_arguments)]
unsafe extern "C" fn gui_call(
    op: i32,
    label: *const c_char,
    text: *const c_char,
    input: *const f32,
    count: i32,
    out: *mut f32,
    sbuf: *mut c_char,
    scap: i32,
) -> i32 {
    // SAFETY: see the function's contract.
    let cstr = |p: *const c_char| (!p.is_null()).then(|| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned());
    let inp: &[f32] = if input.is_null() || count <= 0 {
        &[]
    } else {
        // SAFETY: `input` holds `count` floats.
        unsafe { std::slice::from_raw_parts(input, count as usize) }
    };
    let text = cstr(text);
    let with_out = |n: usize, f: &mut dyn FnMut(&mut [f32]) -> i32| -> i32 {
        let mut buf = [0f32; 16];
        let n = if out.is_null() { 0 } else { n.min(buf.len()) };
        if n > 0 {
            // SAFETY: `out` holds at least the op's result floats.
            buf[..n].copy_from_slice(unsafe { std::slice::from_raw_parts(out, n) });
        }
        let r = f(&mut buf[..n]);
        if n > 0 {
            // SAFETY: as above.
            unsafe { std::slice::from_raw_parts_mut(out, n) }.copy_from_slice(&buf[..n]);
        }
        r
    };
    if (200..300).contains(&op) {
        return with_out(handles::scene_out_len(op), &mut |o| handles::scene_op(op, text.as_deref(), inp, o));
    }
    if op == imtk::op::LAST_TEXT {
        let t = imtk::last_text();
        if !sbuf.is_null() && scap > 0 {
            let n = t.len().min(scap as usize - 1);
            // SAFETY: `sbuf` holds `scap` bytes.
            unsafe {
                std::ptr::copy_nonoverlapping(t.as_ptr(), sbuf.cast::<u8>(), n);
                *sbuf.add(n) = 0;
            }
        }
        return t.len() as i32;
    }
    if !imtk::active_pass() {
        return -1; // no GUI pass
    }
    let mut l = cstr(label).unwrap_or_default();
    let right = l.starts_with('\x02');
    if right {
        l.remove(0);
    }
    with_out(gui_out_len(op, inp.len()), &mut |o| imtk::call(op, &l, right, text.as_deref(), inp, o))
}

// ------------------------------------------------------------------ the service hook ("editor.*")

fn defer(f: impl FnOnce(&mut EditorApp) + 'static) {
    zengine_editor_core::app::defer(f);
}

/// The selected objects as `SelectedObjects` lists them (primary first, descendants of other selected objects left
/// out), from the mirror — O(S * depth) via a hash set instead of O(S^2 * depth).
fn mirror_selection(e: &Engine) -> Vec<ObjectId> {
    let (sel, extra) = MIRROR.with(|m| {
        let m = m.borrow();
        (m.selected, m.extra.clone())
    });
    let Ok(scene) = e.scene().try_borrow() else { return Vec::new() };
    let mut all = Vec::with_capacity(1 + extra.len());
    if sel != 0 && scene.is_alive(sel) {
        all.push(sel);
    }
    all.extend(extra.into_iter().filter(|&id| scene.is_alive(id)));
    if all.len() <= 1 {
        return all;
    }
    let selected_set: zengine_core::FastSet<ObjectId> = all.iter().copied().collect();
    all.retain(|&g| {
        let mut cur = scene.transform(g).parent();
        while let Some(p) = cur {
            if selected_set.contains(&p) {
                return false;
            }
            cur = scene.transform(p).parent();
        }
        true
    });
    all
}

/// "editor.*" engine calls of managed code (C++ `EditorService`). False: not an editor service.
pub fn editor_service(s: &str, a1: &str, a2: &str, f: f32, r: &mut f32, out: &mut String) -> bool {
    let Some(e) = Engine::current() else { return false };
    let editing = e.state() == PlayState::Edit;
    let mirror = |f: &mut dyn FnMut(&mut Mirror)| MIRROR.with(|m| f(&mut m.borrow_mut()));
    match s {
        "editor.selection.active" => mirror(&mut |m| {
            *out = if m.selected != 0 { m.selected.to_string() } else { String::new() };
        }),
        "editor.window.root" => {
            // EditorWindow.rootVisualElement
            *r = script_window_root(a1.trim().parse().unwrap_or(0)).handle() as f32;
        }
        "editor.selection.all" => {
            *out = mirror_selection(&e).iter().map(|id| id.to_string()).collect::<Vec<_>>().join(",");
        }
        "editor.selection.set" => {
            let ids: Vec<ObjectId> = {
                let scene = e.scene().try_borrow().ok();
                a1.split(',')
                    .filter_map(|t| t.trim().parse::<ObjectId>().ok())
                    .filter(|&id| id != 0 && scene.as_ref().is_some_and(|s| s.is_alive(id)))
                    .collect()
            };
            let first = ids.first().copied().unwrap_or(0);
            let rest: Vec<ObjectId> = ids.iter().skip(1).copied().collect();
            mirror(&mut |m| {
                m.selected = first;
                m.extra = rest.clone();
                m.selected_asset.clear();
            });
            defer(move |a| {
                a.select(first);
                a.extra_selection.extend(rest);
            });
        }
        "editor.selection.asset" => mirror(&mut |m| *out = m.selected_asset.clone()),
        "editor.tool.get" => mirror(&mut |m| *out = m.custom_tool.clone()),
        "editor.tool.set" => {
            let t = a1.to_string();
            mirror(&mut |m| m.custom_tool = t.clone());
            defer(move |a| a.set_custom_tool(&t));
        }
        "editor.undo.record" => {
            let label = if a1.is_empty() { "Script Change".to_string() } else { a1.to_string() };
            if editing {
                e.mark_scene_dirty();
            }
            defer(move |a| {
                a.change_label = label;
                a.changed_this_frame = true;
            });
        }
        "editor.undo.name" => {
            if !a1.is_empty() {
                let label = a1.to_string();
                defer(move |a| a.change_label = label);
            }
        }
        "editor.undo.undo" => defer(|a| a.do_undo()),
        "editor.undo.redo" => defer(|a| a.do_redo()),
        "editor.setDirty" => {
            if editing {
                e.mark_scene_dirty();
            }
            defer(|a| a.changed_this_frame = true);
        }
        // Applied between frames, never inside a script callback.
        "editor.play.enter" => defer(|a| a.pending_play = 1),
        "editor.play.exit" => defer(|a| a.pending_play = -1),
        "editor.play.isPaused" => *r = if e.state() == PlayState::Paused { 1.0 } else { 0.0 },
        "editor.play.pause" => {
            if !editing {
                e.set_paused(f != 0.0);
            }
        }
        "editor.play.step" => {
            if e.state() == PlayState::Paused {
                e.request_step();
            }
        }
        "editor.time" => *r = MIRROR.with(|m| m.borrow().start.elapsed().as_secs_f64()) as f32,
        "editor.applicationPath" => {
            *out = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        }
        "editor.exit" => {
            let code = f as i32;
            defer(move |a| {
                a.exit_code = code;
                a.exit_requested = true;
                if !a.batch
                    && let Some(w) = a.window.as_mut()
                {
                    w.request_close();
                }
            });
        }
        "editor.status" => {
            let t = a1.to_string();
            defer(move |a| a.set_status(&t, 0));
        }
        "editor.progress" => mirror(&mut |m| {
            m.progress = f;
            m.progress_text = if f < 0.0 { String::new() } else { a1.to_string() };
        }),
        "editor.dialog" => {
            // payload: message \x1f ok \x1f cancel \x1f alt
            let mut parts: Vec<String> = a2.split('\x1f').map(str::to_string).collect();
            parts.resize(4, String::new());
            let (has_cancel, has_alt) = (!parts[2].is_empty(), !parts[3].is_empty());
            if MIRROR.with(|m| m.borrow().quiet) {
                log_info!("Dialog '{a1}': {} -> {}", parts[0], parts[1]);
                *r = 0.0;
                return true;
            }
            let mut msg = format!("{}\n\n[{}]{}", parts[0], parts[1], if has_cancel { " = Yes" } else { "" });
            if has_cancel || has_alt {
                msg = format!("{}\n\nYes = {}", parts[0], parts[1]);
                if has_alt {
                    msg += &format!(", No = {}", parts[3]);
                }
                if has_cancel {
                    msg += &format!(", Cancel = {}", parts[2]);
                }
            }
            let buttons = if has_alt {
                platform::Buttons::YesNoCancel
            } else if has_cancel {
                platform::Buttons::OkCancel
            } else {
                platform::Buttons::Ok
            };
            *r = match platform::message_box(a1, &msg, buttons) {
                platform::Answer::Yes | platform::Answer::Ok => 0.0,
                platform::Answer::No => 2.0,
                platform::Answer::Cancel => 1.0,
            };
        }
        "editor.reveal" => {
            let p = e.db().borrow().absolute_path(a1);
            platform::reveal_in_explorer(&p);
        }
        "editor.open" => {
            let p = Path::new(a1);
            let p = if p.is_absolute() { p.to_path_buf() } else { e.db().borrow().absolute_path(a1) };
            platform::open_with_shell(&p);
        }
        "editor.pickFolder" => {
            if !MIRROR.with(|m| m.borrow().quiet)
                && let Some(p) = platform::pick_folder(if a1.is_empty() { "Select folder" } else { a1 })
            {
                *out = p.to_string_lossy().into_owned();
            }
        }
        s if s.starts_with("editor.assets.") => return asset_service(&e, s, a1, a2, r, out),
        s if s.starts_with("editor.model.") => return model_service(&e, s, a1, a2, r, out),
        _ => return false,
    }
    true
}

/// "editor.assets.*" (AssetDatabase in C#).
fn asset_service(e: &Engine, s: &str, a1: &str, a2: &str, r: &mut f32, out: &mut String) -> bool {
    let Ok(mut db) = e.db().try_borrow_mut() else { return true };
    match s {
        "editor.assets.refresh" => {
            db.refresh();
        }
        "editor.assets.save" => {}
        "editor.assets.createText" => {
            // AssetDatabase.CreateAsset: a file at a project path (replaced when it exists); its GUID.
            let p = a1.replace('\\', "/");
            if !p.starts_with("Assets/") || p.split('/').any(|s| s == ".." || s.is_empty()) {
                return true;
            }
            let abs = db.absolute_path(&p);
            if let Some(dir) = abs.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if zengine_core::files::write_text_file(&abs, a2).is_err() {
                return true;
            }
            db.refresh();
            if let Some(rec) = db.find_by_path(&p) {
                *out = rec.guid.to_string();
            }
        }
        "editor.assets.guidOf" => {
            if let Some(rec) = db.find_by_path(a1) {
                *out = rec.guid.to_string();
            }
        }
        "editor.assets.pathOf" => {
            if let Some(rec) = db.find_by_guid(zengine_core::Guid::parse(a1)) {
                *out = rec.path.clone();
            }
        }
        "editor.assets.isFolder" => {
            let ok = !a1.is_empty() && (a1 == "Assets" || a1.starts_with("Assets/")) && db.absolute_path(a1).is_dir();
            *r = if ok { 1.0 } else { 0.0 };
        }
        "editor.assets.createFolder" => {
            let p = db.unique_path(
                if a1.is_empty() { "Assets" } else { a1 },
                if a2.is_empty() { "New Folder" } else { a2 },
                "",
            );
            let abs = db.absolute_path(&p);
            if abs.exists() || std::fs::create_dir_all(&abs).is_err() {
                return true;
            }
            db.refresh();
            if let Some(rec) = db.find_by_path(&p) {
                *out = rec.guid.to_string();
            }
        }
        "editor.assets.all" => {
            for rec in db.all().iter().filter(|r| !r.is_folder) {
                out.push_str(&rec.path);
                out.push('\n');
            }
        }
        "editor.assets.find" => {
            // "t:Type name words"; folders separated by '\n'.
            let folders = imtk::split_lines(a2);
            let (mut words, mut types) = (Vec::new(), Vec::new());
            for tok in a1.split(' ').filter(|t| !t.is_empty()) {
                match tok.strip_prefix("t:") {
                    Some(t) => types.push(t.to_lowercase()),
                    None => words.push(tok.to_lowercase()),
                }
            }
            for rec in db.all() {
                if rec.is_folder && types.is_empty() {
                    continue;
                }
                if !folders.is_empty()
                    && !folders.iter().any(|fo| !fo.is_empty() && rec.path.starts_with(&format!("{fo}/")))
                {
                    continue;
                }
                if !types.is_empty() {
                    let tn = rec.asset_type.name().to_lowercase();
                    let ok = types.iter().any(|t| {
                        *t == tn || (t == "script" && tn == "monoscript") || (t == "texture2d" && tn == "texture")
                    });
                    if !ok {
                        continue;
                    }
                }
                let name =
                    Path::new(&rec.path).file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
                if words.iter().all(|w| name.contains(w.as_str())) {
                    out.push_str(&rec.guid.to_string());
                    out.push('\n');
                }
            }
        }
        _ => return false,
    }
    true
}

/// Thread-local in-memory modeling sessions for high-speed C# procedural scripts (`ZEngine.Modeling.ModelSession`).
struct ModelSessions {
    next_id: u32,
    docs: std::collections::HashMap<u32, zengine_model::ModelDocument>,
}

impl Default for ModelSessions {
    fn default() -> Self {
        Self { next_id: 1, docs: std::collections::HashMap::new() }
    }
}

thread_local! {
    static MODEL_SESSIONS: RefCell<ModelSessions> = RefCell::new(ModelSessions::default());
}

/// `"editor.model.*"` services powering `ZEngine.Modeling` in C# (`scripts eval`, `[CliCommand]`, editor scripts).
fn model_service(e: &Engine, s: &str, a1: &str, a2: &str, r: &mut f32, out: &mut String) -> bool {
    let ok_json = |data: serde_json::Value| -> String { serde_json::json!({ "ok": true, "data": data }).to_string() };
    let err_json = |msg: &str| -> String { serde_json::json!({ "ok": false, "error": msg }).to_string() };

    if s == "editor.model.call" {
        let params: zengine_core::Json = match serde_json::from_str(if a2.is_empty() { "{}" } else { a2 }) {
            Ok(v) => v,
            Err(err) => {
                *out = err_json(&format!("invalid params JSON: {err}"));
                return true;
            }
        };
        let Ok(mut db) = e.db().try_borrow_mut() else {
            *out = err_json("asset database busy");
            return true;
        };
        let root = db.project_root().to_path_buf();
        let mut ws = zengine_remote::ops::workspace::Workspace::attach(&root, &mut db);
        let p = zengine_remote::ops::Params::new(&params);
        match zengine_remote::ops::model::run(&mut ws, a1, &p) {
            Ok(rep) => {
                *r = 1.0;
                *out = serde_json::json!({ "ok": true, "data": rep.data, "human": rep.human }).to_string();
            }
            Err(err) => {
                *r = 0.0;
                *out = err_json(&err.message);
            }
        }
        return true;
    }

    match s {
        "editor.model.session.new" => {
            let name = if a1.is_empty() { "Model" } else { a1 };
            let initial = (!a2.trim().is_empty()).then(|| serde_json::from_str(a2).map(|p| ("Body", p))).transpose();
            let doc = match initial
                .map_err(|e| e.to_string())
                .and_then(|p| zengine_model::recipe::start(name, p).map_err(|e| e.message))
            {
                Ok(doc) => doc,
                Err(msg) => {
                    *r = 0.0;
                    *out = err_json(&msg);
                    return true;
                }
            };
            let id = MODEL_SESSIONS.with(|st| {
                let mut st = st.borrow_mut();
                let id = st.next_id;
                st.next_id += 1;
                st.docs.insert(id, doc);
                id
            });
            *r = id as f32;
            *out = ok_json(serde_json::json!({ "id": id }));
        }
        "editor.model.session.open" => {
            let abs = {
                let db = e.db().borrow();
                let p = Path::new(a1);
                if p.is_absolute() { p.to_path_buf() } else { db.absolute_path(a1) }
            };
            match zengine_model::ModelDocument::load_file(&abs) {
                Ok(doc) => {
                    let id = MODEL_SESSIONS.with(|st| {
                        let mut st = st.borrow_mut();
                        let id = st.next_id;
                        st.next_id += 1;
                        st.docs.insert(id, doc);
                        id
                    });
                    *r = id as f32;
                    *out = ok_json(serde_json::json!({ "id": id }));
                }
                Err(err) => {
                    *r = 0.0;
                    *out = err_json(&err.message);
                }
            }
        }
        "editor.model.session.step" => {
            let id: u32 = a1.parse().unwrap_or(0);
            let root = e.db().borrow().project_root().to_owned();
            let step: zengine_model::recipe::RecipeStep =
                match serde_json::from_str(a2).map_err(|err| err.to_string()).and_then(|mut raw| {
                    zengine_model::brush::Resolver::new(&root).step(&mut raw).map_err(|e| e.message)?;
                    serde_json::from_value(raw).map_err(|err| err.to_string())
                }) {
                    Ok(v) => v,
                    Err(err) => {
                        *out = err_json(&format!("invalid step JSON: {err}"));
                        return true;
                    }
                };
            MODEL_SESSIONS.with(|st| {
                let mut st = st.borrow_mut();
                let Some(doc) = st.docs.get_mut(&id) else {
                    *out = err_json("invalid model session id");
                    return;
                };
                // An edit and its history entry must either both succeed or both be discarded.
                // Temporarily take `doc.history` out before cloning so staging never clones the undo stack.
                let saved_history = std::mem::take(&mut doc.history);
                let mut staging = (!saved_history.is_empty()).then(|| doc.clone());
                let target = staging.as_mut().unwrap_or(doc);
                match zengine_model::recipe::execute_step(target, 0, &step) {
                    Ok(rep) => {
                        if let Some(recipe) = &mut target.recipe {
                            recipe.steps.push(step.clone());
                        }
                        target.history = saved_history;
                        if let Err(e) = target.record_edit(&rep.op, std::slice::from_ref(&step)) {
                            if let Some(mut next) = staging {
                                doc.history = std::mem::take(&mut next.history);
                            }
                            *out = err_json(&e.message);
                            return;
                        }
                        if let Some(next) = staging {
                            *doc = next;
                        }
                        *r = 1.0;
                        *out = ok_json(serde_json::to_value(&rep).unwrap_or_default());
                    }
                    Err(err) => {
                        doc.history = saved_history;
                        *out = err_json(&err.message);
                    }
                }
            });
        }
        "editor.model.session.check" => {
            let id: u32 = a1.parse().unwrap_or(0);
            let opts = match serde_json::from_str(if a2.trim().is_empty() { "{}" } else { a2 }) {
                Ok(opts) => opts,
                Err(err) => {
                    *out = err_json(&format!("invalid model check options: {err}"));
                    return true;
                }
            };
            MODEL_SESSIONS.with(|st| {
                let st = st.borrow();
                let Some(doc) = st.docs.get(&id) else {
                    *out = err_json("invalid model session id");
                    return;
                };
                let rep = zengine_model::check::check_assembly(doc, &opts);
                *r = if rep.passed { 1.0 } else { 0.0 };
                *out = ok_json(serde_json::to_value(&rep).unwrap_or_default());
            });
        }
        "editor.model.session.describe" => {
            let id: u32 = a1.parse().unwrap_or(0);
            MODEL_SESSIONS.with(|st| {
                let st = st.borrow();
                let Some(doc) = st.docs.get(&id) else {
                    *out = err_json("invalid model session id");
                    return;
                };
                let parts: Vec<_> = doc
                    .parts
                    .iter()
                    .map(|p| serde_json::json!({ "name": p.name, "summary": doc.evaluate_part_mesh(p).describe() }))
                    .collect();
                *r = 1.0;
                *out =
                    ok_json(serde_json::json!({ "name": doc.name, "parts": parts, "bones": doc.skeleton.bones.len() }));
            });
        }
        "editor.model.session.sheet" => {
            let id: u32 = a1.parse().unwrap_or(0);
            let args: zengine_core::Json = serde_json::from_str(a2).unwrap_or_default();
            let out_raw = args["out"].as_str().unwrap_or("");
            let opts: zengine_model::render_sheet::SheetOpts =
                serde_json::from_value(args["opts"].clone()).unwrap_or_default();
            let out_abs = {
                let db = e.db().borrow();
                let p = Path::new(out_raw);
                if p.is_absolute() { p.to_path_buf() } else { db.absolute_path(out_raw) }
            };
            MODEL_SESSIONS.with(|st| {
                let st = st.borrow();
                let Some(doc) = st.docs.get(&id) else {
                    *out = err_json("invalid model session id");
                    return;
                };
                match zengine_model::render_sheet::render_document_sheet(doc, &opts, &out_abs) {
                    Ok(rep) => {
                        *r = 1.0;
                        *out = ok_json(serde_json::to_value(&rep).unwrap_or_default());
                    }
                    Err(err) => *out = err_json(&err.message),
                }
            });
        }
        "editor.model.session.save" | "editor.model.session.export" => {
            let id: u32 = a1.parse().unwrap_or(0);
            let is_export = s.ends_with("export");
            let rel_norm = a2.replace('\\', "/");
            let abs = {
                let db = e.db().borrow();
                let p = Path::new(&rel_norm);
                if p.is_absolute() { p.to_path_buf() } else { db.absolute_path(&rel_norm) }
            };
            let res = MODEL_SESSIONS.with(|st| {
                let st = st.borrow();
                let Some(doc) = st.docs.get(&id) else {
                    return Err("invalid model session id".to_owned());
                };
                if is_export {
                    zengine_model::glb::export_glb_file(doc, &abs).map_err(|e| e.message)
                } else {
                    doc.save_file(&abs).map_err(|e| e.message)
                }
            });
            match res {
                Ok(()) => {
                    if let Ok(mut db) = e.db().try_borrow_mut() {
                        db.refresh();
                        if let Some(rec) = db.find_by_path(&rel_norm).cloned() {
                            db.invalidate_asset(&rec.guid.to_string());
                        }
                    }
                    *r = 1.0;
                    *out = ok_json(serde_json::json!({ "path": rel_norm }));
                }
                Err(msg) => *out = err_json(&msg),
            }
        }
        "editor.model.session.close" => {
            let id: u32 = a1.parse().unwrap_or(0);
            MODEL_SESSIONS.with(|st| {
                st.borrow_mut().docs.remove(&id);
            });
            *r = 1.0;
            *out = ok_json(serde_json::json!({ "closed": id }));
        }
        _ => return false,
    }
    true
}

/// `[MenuItem]` shortcut syntax ("%#k": % or ^ Ctrl, # Shift, & Alt, _ no modifier; then a letter, digit, F1..F12
/// or LEFT, RIGHT, UP, DOWN, HOME, END, PGUP, PGDN, INS, DEL, TAB, SPACE, BACKSPACE). Empty when the key is unknown.
pub fn parse_menu_shortcut(spec: &str) -> KeyCombo {
    let mut c = KeyCombo::default();
    let mut rest = spec;
    while let Some(ch) = rest.chars().next() {
        match ch {
            '%' | '^' => c.ctrl = true,
            '#' => c.shift = true,
            '&' => c.alt = true,
            '_' => {}
            _ => break,
        }
        rest = &rest[1..];
    }
    let k = rest.to_ascii_uppercase();
    let b = k.as_bytes();
    if b.len() == 1 && b[0].is_ascii_uppercase() {
        c.key = gui::letter(b[0] as char);
    } else if b.len() == 1 && b[0].is_ascii_digit() {
        c.key = gui::digit((b[0] - b'0') as i32);
    } else if b.len() >= 2 && b[0] == b'F' && b[1].is_ascii_digit() {
        let n: i32 = k[1..].chars().take_while(char::is_ascii_digit).collect::<String>().parse().unwrap_or(0);
        if (1..=12).contains(&n) {
            c.key = gui::function(n);
        }
    } else {
        use gui::key;
        let named = [
            ("LEFT", key::LEFT),
            ("RIGHT", key::RIGHT),
            ("UP", key::UP),
            ("DOWN", key::DOWN),
            ("HOME", key::HOME),
            ("END", key::END),
            ("PGUP", key::PAGE_UP),
            ("PGDN", key::PAGE_DOWN),
            ("INS", key::INSERT),
            ("DEL", key::DELETE),
            ("TAB", key::TAB),
            ("SPACE", key::SPACE),
            ("BACKSPACE", key::BACKSPACE),
        ];
        if let Some(&(_, kc)) = named.iter().find(|(n, _)| *n == k) {
            c.key = kc;
        }
    }
    if c.key == 0 { KeyCombo::default() } else { c }
}

fn jbool(j: &Json, k: &str, d: bool) -> bool {
    j.get(k).and_then(Json::as_bool).unwrap_or(d)
}
fn jstr(j: &Json, k: &str, d: &str) -> String {
    j.get(k).and_then(Json::as_str).unwrap_or(d).to_string()
}
fn ji32(j: &Json, k: &str, d: i32) -> i32 {
    j.get(k).and_then(Json::as_i64).map_or(d, |v| v as i32)
}
fn jf32(j: &Json, k: &str, d: f32) -> f32 {
    j.get(k).and_then(Json::as_f64).map_or(d, |v| v as f32)
}

fn build_script_progress_ui(f: &mut Form<EditorApp>) {
    zengine_editor_core::shell::use_styles(f);
    f.begin_box("progress");
    f.dyn_text(|_| script_progress().1, "");
    f.progress(
        |_| script_progress().0.clamp(0.0, 1.0),
        Some(Box::new(|_| format!("{:.0}%", script_progress().0.clamp(0.0, 1.0) * 100.0))),
    );
    f.end();
}

// Entry points other modules call (Inspector, Scene view, settings pages).

pub(crate) trait EditorScriptingExt {
    fn install_editor_hooks(&mut self);
    fn sync_service_mirror(&self);
    fn script_call(&mut self, cmd: &Json) -> Json;
    fn refresh_script_menus(&mut self);
    fn invoke_script_menu(&mut self, path: &str, context_component: u32) -> bool;
    fn draw_script_menu_items(&mut self, prefix: &str, context_component: u32, separator_first: bool) -> bool;
    fn draw_script_top_menus(&mut self);
    fn run_pending_script_menus(&mut self);
    fn update_script_windows(&mut self);
    fn draw_script_window_menu(&mut self);
    fn save_script_windows(&mut self);
    fn restore_script_windows(&mut self);
    fn refresh_script_extras(&mut self);
    fn refresh_custom_tools(&mut self);
    fn custom_tool_available(&self, type_name: &str) -> bool;
    fn set_custom_tool(&mut self, type_name: &str);
    fn update_script_gizmos(&mut self);
    fn draw_gizmo_menu(&mut self);
    fn load_gizmo_settings(&mut self);
    fn gizmo_settings_json(&self) -> Json;
    fn save_gizmo_settings(&self);
    fn run_execute_method_batch(&mut self, project: &Path) -> i32;
    fn execute_method(&mut self, method: &str) -> i32;
    fn has_managed_inspector(&mut self, script_type: &str) -> bool;
    fn draw_managed_inspector(&mut self, script: ObjectId);
    fn apply_script_changes(&mut self, changes: &Json);
    fn begin_script_gui_pass(&mut self);
    fn end_script_gui_pass(&mut self);
}

impl EditorScriptingExt for EditorApp {
    // ------------------------------------------------------------------ hooks

    /// Installs the editor API for managed code (before scripts load: `[InitializeOnLoad]` code may use it).
    fn install_editor_hooks(&mut self) {
        bridge::set_editor_hooks(EditorHooks { gui: Some(gui_call), service: Some(Rc::new(editor_service)) });
        self.sync_service_mirror();
    }

    /// Copies the editor state the "editor.*" services read (selection, custom tool, run mode) into their mirror.
    /// Called before the editor calls scripts.
    fn sync_service_mirror(&self) {
        let quiet = self.batch || self.auto.active || self.ephemeral || self.window.is_none();
        MIRROR.with(|m| {
            let mut m = m.borrow_mut();
            m.selected = self.selected;
            m.extra.clone_from(&self.extra_selection);
            m.selected_asset.clone_from(&self.selected_asset);
            m.custom_tool = if self.tool == Tool::Custom { self.custom_tool.clone() } else { String::new() };
            m.quiet = quiet;
            m.batch = self.batch;
        });
    }

    /// A call into the scripts, with the renderer lent to them ([`EditorApp::with_scripts_renderer`]).
    fn script_call(&mut self, cmd: &Json) -> Json {
        self.sync_service_mirror();
        self.with_scripts_renderer(|a| a.engine.scripts().call(cmd))
    }

    // ------------------------------------------------------------------ menus

    /// Refreshes `script_menus` from the scripts when their code changed.
    fn refresh_script_menus(&mut self) {
        let generation = self.engine.scripts().code_generation();
        if generation == self.editor_scripting.script_menus_gen {
            return;
        }
        self.editor_scripting.script_menus_gen = generation;
        self.script_menus.clear();
        let list =
            if self.engine.scripts().ready() { self.script_call(&json!({"cmd": "editorMenus"})) } else { Json::Null };
        let Some(list) = list.as_array() else { return };
        for m in list {
            let key = parse_menu_shortcut(&jstr(m, "shortcut", ""));
            let item = zengine_editor_core::shortcuts::ScriptMenuItem {
                path: jstr(m, "path", ""),
                priority: ji32(m, "priority", 1000),
                validate: jbool(m, "validate", false),
                shortcut: key.to_text(),
                key,
            };
            if !item.path.is_empty() {
                self.script_menus.push(item);
            }
        }
    }

    /// Invokes a `[MenuItem]` by path (context: the component of a CONTEXT/ menu): true when it ran.
    fn invoke_script_menu(&mut self, path: &str, context_component: u32) -> bool {
        let mut cmd = json!({"cmd": "menuInvoke", "path": path});
        if context_component != 0 {
            cmd["context"] = json!(context_component);
        }
        let r = self.script_call(&cmd);
        jbool(&r, "ok", false)
    }

    /// `[MenuItem]` entries below `prefix` ("Tools/", "CONTEXT/Rigidbody/") as menu adapter items; a priority gap
    /// of more than 10 starts a group. True when any was drawn.
    fn draw_script_menu_items(&mut self, prefix: &str, context_component: u32, separator_first: bool) -> bool {
        self.refresh_script_menus();
        let mut any = false;
        let mut last_priority = i32::MIN;
        let mut submenus: Vec<String> = Vec::new();
        let items = self.script_menus.clone();
        for item in &items {
            let Some(rest) = item.path.strip_prefix(prefix).filter(|r| !r.is_empty()) else { continue };
            let sub = rest.find('/').map(|i| rest[..i].to_string()).unwrap_or_default();
            if !sub.is_empty() && submenus.contains(&sub) {
                continue;
            }
            if !any && separator_first {
                menu::separator();
            } else if any && item.priority.saturating_sub(last_priority) > 10 {
                menu::separator(); // priority gap = group separator
            }
            any = true;
            last_priority = item.priority;
            if !sub.is_empty() {
                submenus.push(sub.clone());
                if menu::begin_menu(&sub, true) {
                    self.draw_script_menu_items(&format!("{prefix}{sub}/"), context_component, false);
                    menu::end_menu();
                }
                continue;
            }
            let mut enabled = true;
            if item.validate {
                let mut cmd = json!({"cmd": "menuValidate", "path": item.path});
                if context_component != 0 {
                    cmd["context"] = json!(context_component);
                }
                enabled = jbool(&self.script_call(&cmd), "ok", false);
            }
            let shortcut = self.shortcut_text(&format!("Menu/{}", item.path));
            if menu::menu_item(rest, shortcut.as_deref(), false, enabled) {
                // Run after the menu closes (scripts may open windows).
                self.pending_menu.push((item.path.clone(), context_component));
            }
        }
        any
    }

    /// Top-level menus added by scripts ("Tools", ...).
    fn draw_script_top_menus(&mut self) {
        self.refresh_script_menus();
        const BUILTIN: [&str; 7] = ["File", "Edit", "Assets", "GameObject", "Window", "Help", "CONTEXT"];
        let mut tops: Vec<String> = Vec::new();
        for item in &self.script_menus {
            let Some(i) = item.path.find('/') else { continue };
            let top = &item.path[..i];
            if !BUILTIN.contains(&top) && !tops.iter().any(|t| t == top) {
                tops.push(top.to_string());
            }
        }
        for top in tops {
            if menu::begin_menu(&top, true) {
                self.draw_script_menu_items(&format!("{top}/"), 0, false);
                menu::end_menu();
            }
        }
    }

    /// Runs the `[MenuItem]`s chosen since the last frame (menus, shortcuts, commands).
    fn run_pending_script_menus(&mut self) {
        let work = std::mem::take(&mut self.pending_menu);
        for (path, ctx) in work {
            if !self.invoke_script_menu(&path, ctx) {
                continue;
            }
            if self.editing() {
                self.changed_this_frame = true;
                if self.change_label.is_empty() {
                    self.change_label = path;
                }
            }
        }
    }

    // ------------------------------------------------------------------ windows

    /// Script windows (EditorWindow), the pending `[MenuItem]` invocations and play requests, change notifications
    /// (selection, hierarchy, project) and the script progress bar.
    fn update_script_windows(&mut self) {
        let e = self.engine.clone();
        if !e.scripts().ready() {
            return;
        }
        self.sync_service_mirror();
        self.run_pending_script_menus();
        if self.pending_play > 0 && e.state() == PlayState::Edit {
            self.enter_play();
        } else if self.pending_play < 0 && e.state() != PlayState::Edit {
            self.exit_play();
        }
        self.pending_play = 0;

        // Change notifications for Selection.selectionChanged, OnHierarchyChange and OnProjectChange.
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.selected_asset.hash(&mut hasher);
        self.selected.hash(&mut hasher);
        self.extra_selection.hash(&mut hasher);
        let sel_hash = hasher.finish();
        let objects = self.scene().objects().len();
        let assets = self.db().all().len();
        let st = &mut self.editor_scripting;
        let flags = if sel_hash != st.last_selection_hash { 1 } else { 0 }
            | if objects != st.last_object_count || self.hierarchy_dirty { 2 } else { 0 }
            | if assets != st.last_asset_count { 4 } else { 0 };
        st.last_selection_hash = sel_hash;
        st.last_object_count = objects;
        st.last_asset_count = assets;
        self.hierarchy_dirty = false;
        // Direct call: no JSON either way while no script windows or Progress tasks are open (the reply then is empty).
        let reply = match e.scripts().editor_tick(flags) {
            Some(r) => {
                self.editor_scripting.script_progress_active =
                    Some(r.get("hasProgress").and_then(Json::as_bool).unwrap_or(false));
                r
            }
            None => {
                self.editor_scripting.script_progress_active = None;
                // Older managed code.
                let mut tick = json!({"cmd": "editorTick"});
                if flags & 1 != 0 {
                    tick["selectionChanged"] = json!(true);
                }
                if flags & 2 != 0 {
                    tick["hierarchyChanged"] = json!(true);
                }
                if flags & 4 != 0 {
                    tick["projectChanged"] = json!(true);
                }
                e.scripts().call(&tick)
            }
        };
        let mut windows = Vec::new();
        if let Some(list) = reply.get("windows").and_then(Json::as_array) {
            for w in list {
                let rect = w.get("rect").and_then(Json::as_array).filter(|r| r.len() == 4).map(|r| {
                    let f = |i: usize| r[i].as_f64().unwrap_or(0.0) as f32;
                    [f(0), f(1), f(2), f(3)]
                });
                windows.push(ScriptWindow {
                    id: ji32(w, "id", 0),
                    title: jstr(w, "title", "Window"),
                    type_name: jstr(w, "type", ""),
                    index: ji32(w, "index", 0),
                    min_w: jf32(w, "minW", 100.0),
                    min_h: jf32(w, "minH", 100.0),
                    focus: jbool(w, "focus", false),
                    rect,
                });
            }
        }
        // Panels of closed windows go away with them.
        let dropped: Vec<Rc<RefCell<UiHost>>> = with_windows(|p| {
            p.titles = windows.iter().map(|w| (w.id, w.title.clone())).collect();
            p.roots.retain(|id, _| windows.iter().any(|w| w.id == *id));
            let gone: Vec<i32> = p.hosts.keys().copied().filter(|id| !windows.iter().any(|w| w.id == *id)).collect();
            gone.iter().filter_map(|id| p.hosts.remove(id)).collect()
        });
        drop(dropped);
        self.editor_scripting.script_windows = windows.clone();

        for w in &windows {
            let name = w.window_name();
            let vp = gui::main_viewport();
            gui::set_next_window_pos(Vec2::new(
                vp.work_pos.x + vp.work_size.x * 0.5,
                vp.work_pos.y + vp.work_size.y * 0.45,
            ));
            gui::set_next_window_size(Vec2::new(w.min_w.max(440.0), w.min_h.max(480.0)));
            if let Some(r) = w.rect {
                gui::set_next_window_pos(Vec2::new(r[0], r[1]));
                gui::set_next_window_size(Vec2::new(r[2], r[3]));
            }
            if w.focus {
                gui::set_next_window_focus();
            }
            let mut open = true;
            script_window_root(w.id); // every script window is a UI Toolkit panel
            let host = with_windows(|p| p.hosts.get(&w.id).cloned());
            let visible = zengine_editor_core::dock::dock_begin(&name, Some(&mut open), 0);
            if visible && let Some(host) = host {
                let (pos, size) = (gui::window_pos(), gui::window_size());
                let cmd = json!({
                    "cmd": "windowGUI",
                    "id": w.id,
                    "rect": [pos.x, pos.y, size.x, size.y],
                    "focused": gui::is_window_focused(),
                });
                // OnGUI builds UI Toolkit elements at the top of the root (above CreateGUI's content).
                WINDOW_CMD.with(|c| *c.borrow_mut() = cmd);
                PASS.with(|p| p.borrow_mut().hovered = gui::is_window_hovered());
                if let Ok(mut h) = host.try_borrow_mut() {
                    h.draw(&name, Vec2::default());
                }
                WINDOW_CMD.with(|c| *c.borrow_mut() = Json::Null);
            }
            gui::end();
            if !open {
                e.scripts().call(&json!({"cmd": "windowClose", "id": w.id}));
            }
        }

        let (progress, _) = script_progress();
        if progress >= 0.0 {
            // EditorUtility.DisplayProgressBar
            let vp = gui::main_viewport();
            gui::set_next_window_pos(Vec2::new(
                vp.work_pos.x + vp.work_size.x * 0.5 - 210.0,
                vp.work_pos.y + vp.work_size.y * 0.5 - 35.0,
            ));
            gui::set_next_window_size(Vec2::new(420.0, 70.0));
            gui::begin("##scriptprogress", gui::flags::TOPMOST);
            self.toolkit_window("Progress", |f, _| build_script_progress_ui(f), None, 0.0, 0.0);
            gui::end();
        }
    }

    /// Window > (script windows).
    fn draw_script_window_menu(&mut self) {
        if self.editor_scripting.script_windows.is_empty() {
            return;
        }
        menu::separator();
        for w in self.editor_scripting.script_windows.clone() {
            if menu::menu_item(&format!("{}##ewm{}", w.title, w.id), None, false, true) {
                self.focus_window(&w.window_name());
            }
        }
    }

    /// Open script windows and their serialized fields, for the next session (`Library/EditorWindows.json`).
    fn save_script_windows(&mut self) {
        if !self.has_project || self.ephemeral || !self.engine.scripts().ready() {
            return;
        }
        let r = self.script_call(&json!({"cmd": "windowState"}));
        let Some(w) = r.get("windows") else { return };
        let _ = zengine_core::files::write_text_file(
            self.project_root.join("Library").join("EditorWindows.json"),
            &zengine_editor_core::json_dump(w, 2),
        );
    }

    fn restore_script_windows(&mut self) {
        if self.ephemeral || !self.engine.scripts().ready() {
            return;
        }
        let Ok(text) =
            zengine_core::files::read_text_file(self.project_root.join("Library").join("EditorWindows.json"))
        else {
            return;
        };
        if let Ok(w @ Json::Array(_)) = serde_json::from_str::<Json>(&text)
            && w.as_array().is_some_and(|a| !a.is_empty())
        {
            self.script_call(&json!({"cmd": "windowRestore", "windows": w}));
        }
    }

    // ------------------------------------------------------------------ settings pages and shortcuts from scripts

    /// `[SettingsProvider]` pages and `[Shortcut]` commands from scripts (commands "Scripts/`<id>`").
    fn refresh_script_extras(&mut self) {
        let generation = self.engine.scripts().code_generation();
        if generation == self.editor_scripting.script_extras_gen {
            return;
        }
        self.editor_scripting.script_extras_gen = generation;
        let ready = self.engine.scripts().ready();
        self.editor_scripting.script_settings =
            if ready { self.script_call(&json!({"cmd": "settingsProviders"})) } else { Json::Array(Vec::new()) };
        self.shortcuts.commands.retain(|c| !c.id.starts_with("Scripts/"));
        let list = if ready { self.script_call(&json!({"cmd": "scriptShortcuts"})) } else { Json::Null };
        for s in list.as_array().into_iter().flatten() {
            let id = jstr(s, "id", "");
            let key = jstr(s, "key", "");
            let run_id = id.clone();
            self.add_command(&format!("Scripts/{id}"), "Global", &key, move |a| {
                a.script_call(&json!({"cmd": "runShortcut", "id": run_id}));
            });
        }
    }

    // ------------------------------------------------------------------ custom tools

    fn refresh_custom_tools(&mut self) {
        let generation = self.engine.scripts().code_generation();
        if generation == self.editor_scripting.custom_tools_gen {
            return;
        }
        self.editor_scripting.custom_tools_gen = generation;
        let list =
            if self.engine.scripts().ready() { self.script_call(&json!({"cmd": "editorTools"})) } else { Json::Null };
        self.editor_scripting.custom_tools = list
            .as_array()
            .into_iter()
            .flatten()
            .map(|t| CustomTool {
                type_name: jstr(t, "type", ""),
                name: jstr(t, "name", ""),
                target: jstr(t, "target", ""),
            })
            .collect();
        if self.tool == Tool::Custom
            && !self.editor_scripting.custom_tools.iter().any(|t| t.type_name == self.custom_tool)
        {
            self.tool = self.previous_tool;
        }
    }

    /// The tool exists and applies to the selection (a component tool needs a selected object carrying its target
    /// component or script).
    fn custom_tool_available(&self, type_name: &str) -> bool {
        let Some(t) = self.editor_scripting.custom_tools.iter().find(|t| t.type_name == type_name) else {
            return false;
        };
        if t.target.is_empty() {
            return true;
        }
        let selection = self.selected_objects();
        let scene = self.scene();
        for go in selection {
            let Some(o) = scene.get(go) else { continue };
            for &c in o.components() {
                let Some(entry) = scene.component(c) else { continue };
                if entry.data.type_name() == t.target {
                    return true;
                }
                if let Some(sc) = scene.get_as::<ScriptComponent>(c) {
                    let short = sc.script_type.rsplit('.').next().unwrap_or("");
                    if sc.script_type == t.target || (sc.script_type.contains('.') && short == t.target) {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Activates an `[EditorTool]` class (Tool::Custom); "" goes back to the previous tool.
    fn set_custom_tool(&mut self, type_name: &str) {
        if type_name.is_empty() {
            if self.tool == Tool::Custom {
                self.tool = self.previous_tool;
            }
            return;
        }
        if self.tool != Tool::Custom {
            self.previous_tool = self.tool;
        }
        self.custom_tool = type_name.to_string();
        self.tool = Tool::Custom;
    }

    // ------------------------------------------------------------------ gizmos

    /// OnDrawGizmos / OnDrawGizmosSelected / `[DrawGizmo]` of the scene's scripts into the engine's gizmo lines.
    fn update_script_gizmos(&mut self) {
        let e = self.engine.clone();
        e.gizmo_lines().clear();
        let st = &self.editor_scripting;
        if !e.scripts().ready() || !(self.show_gizmos || st.game_gizmos) || !st.gizmo_cats.scripts {
            return;
        }
        let generation = e.scripts().code_generation();
        if generation != self.editor_scripting.gizmo_types_gen {
            self.editor_scripting.gizmo_types_gen = generation;
            let t = self.script_call(&json!({"cmd": "gizmoTypes"}));
            self.editor_scripting.gizmo_types =
                t.as_array().into_iter().flatten().filter_map(|n| n.as_str().map(str::to_string)).collect();
            self.editor_scripting.gizmo_types_set = self.editor_scripting.gizmo_types.iter().cloned().collect();
        }
        if self.editor_scripting.gizmo_types_set.is_empty() {
            return;
        }
        let mut items = Vec::new();
        {
            let scene = self.scene();
            let comps = scene.view::<ScriptComponent>();
            if comps.is_empty() {
                return;
            }
            let st = &self.editor_scripting;
            let sel_set: Option<zengine_core::FastSet<ObjectId>> = (!self.extra_selection.is_empty()).then(|| {
                let mut s = zengine_core::FastSet::default();
                if self.selected != 0 {
                    s.insert(self.selected);
                }
                s.extend(self.extra_selection.iter().copied());
                s
            });
            let is_sel = |id: ObjectId| match &sel_set {
                Some(s) => s.contains(&id),
                None => id != 0 && id == self.selected,
            };
            // Script components only (the scene's cached slice), in scene order.
            for &c in comps.iter() {
                let (Some(entry), Some(sc)) = (scene.component(c), scene.get_as::<ScriptComponent>(c)) else {
                    continue;
                };
                if !entry.enabled || !st.gizmo_types_set.contains(&sc.script_type) {
                    continue;
                }
                if st.gizmo_cats.hidden_scripts.contains(&sc.script_type) {
                    continue;
                }
                let go = entry.owner;
                let Some(o) = scene.get(go) else { continue };
                let visible = !self.scene_hidden.contains(&go) && (self.layer_hidden >> (o.layer & 31)) & 1 == 0;
                if !scene.active_in_hierarchy(go) || !visible {
                    continue;
                }
                let selected = is_sel(go);
                let mut in_selection = selected;
                if !in_selection && (self.selected != 0 || !self.extra_selection.is_empty()) {
                    let mut t = scene.transform(go).parent();
                    while let Some(id) = t {
                        if is_sel(id) {
                            in_selection = true;
                            break;
                        }
                        t = scene.transform(id).parent();
                    }
                }
                items.push(json!({"comp": c, "go": go, "selected": selected,
                                  "active": go == self.selected, "inSelection": in_selection}));
            }
        }
        if !items.is_empty() {
            self.script_call(&json!({"cmd": "drawGizmos", "items": items}));
        }
    }

    /// The Scene view's Gizmos menu (menu adapter calls).
    fn draw_gizmo_menu(&mut self) {
        let mut changed = false;
        let c = &mut self.editor_scripting.gizmo_cats;
        changed |= menu::checkbox("Cameras", &mut c.cameras);
        changed |= menu::checkbox("Lights", &mut c.lights);
        changed |= menu::checkbox("Colliders", &mut c.colliders);
        changed |= menu::checkbox("Audio", &mut c.audio);
        menu::separator();
        changed |= menu::checkbox("Scripts", &mut c.scripts);
        let scripts_on = c.scripts;
        for t in self.editor_scripting.gizmo_types.clone() {
            let c = &mut self.editor_scripting.gizmo_cats;
            let mut on = !c.hidden_scripts.contains(&t);
            if menu::menu_item_toggle(&format!("    {t}##gz"), None, &mut on, scripts_on) {
                if on {
                    c.hidden_scripts.remove(&t);
                } else {
                    c.hidden_scripts.insert(t);
                }
                changed = true;
            }
        }
        if self.editor_scripting.gizmo_types.is_empty() {
            menu::caption("    (no script gizmos)");
        }
        if changed {
            self.save_gizmo_settings();
        }
    }

    /// Gizmo switches, snapping, Scene view effects, layer visibility and the handle position
    /// (`Library/GizmoSettings.json`).
    fn load_gizmo_settings(&mut self) {
        self.editor_scripting.gizmo_cats = GizmoCategories::default();
        self.snap = SnapSettings::default();
        self.scene_fx = SceneFx::default();
        self.layer_hidden = 0;
        self.layer_locked = 0;
        self.handle_center = false;
        let Ok(text) =
            zengine_core::files::read_text_file(self.project_root.join("Library").join("GizmoSettings.json"))
        else {
            return;
        };
        let Ok(j) = serde_json::from_str::<Json>(&text) else { return };
        if !j.is_object() {
            return;
        }
        let c = &mut self.editor_scripting.gizmo_cats;
        c.cameras = jbool(&j, "cameras", true);
        c.lights = jbool(&j, "lights", true);
        c.colliders = jbool(&j, "colliders", true);
        c.audio = jbool(&j, "audio", true);
        c.scripts = jbool(&j, "scripts", true);
        if let Some(s) = j.get("snap").filter(|s| s.is_object()) {
            let n = &mut self.snap;
            n.move_ = jf32(s, "move", n.move_);
            n.rotate = jf32(s, "rotate", n.rotate);
            n.scale = jf32(s, "scale", n.scale);
            n.grid = jbool(s, "grid", n.grid);
            n.grid_size = jf32(s, "gridSize", n.grid_size);
        }
        self.grid_opacity = jf32(&j, "gridOpacity", 1.0).clamp(0.0, 1.0);
        if let Some(h) = j.get("hiddenScripts").and_then(Json::as_array) {
            c.hidden_scripts.extend(h.iter().filter_map(|s| s.as_str().map(str::to_string)));
        }
        if let Some(s) = j.get("sceneFx").filter(|s| s.is_object()) {
            let fx = &mut self.scene_fx;
            fx.lighting = jbool(s, "lighting", true);
            fx.skybox = jbool(s, "skybox", true);
            fx.fog = jbool(s, "fog", true);
            // Under a new name: "post" was false in every saved file, whoever chose it, and the Scene view now shows
            // what the game shows.
            fx.post = jbool(s, "imageEffects", true);
            fx.particles = jbool(s, "particles", true);
            fx.antialiasing = jbool(s, "antialiasing", true);
        }
        self.layer_hidden = j.get("layerHidden").and_then(Json::as_u64).unwrap_or(0) as u32;
        self.layer_locked = j.get("layerLocked").and_then(Json::as_u64).unwrap_or(0) as u32;
        self.handle_center = jbool(&j, "handleCenter", false);
    }

    /// The content of `Library/GizmoSettings.json` (key order of the C++ editor).
    fn gizmo_settings_json(&self) -> Json {
        let c = &self.editor_scripting.gizmo_cats;
        let (s, fx) = (&self.snap, &self.scene_fx);
        json!({
            "cameras": c.cameras, "lights": c.lights, "colliders": c.colliders, "audio": c.audio, "scripts": c.scripts,
            "hiddenScripts": c.hidden_scripts.iter().collect::<Vec<_>>(),
            "snap": {"move": s.move_ as f64, "rotate": s.rotate as f64, "scale": s.scale as f64, "grid": s.grid,
                     "gridSize": s.grid_size as f64},
            "sceneFx": {"lighting": fx.lighting, "skybox": fx.skybox, "fog": fx.fog, "imageEffects": fx.post,
                        "particles": fx.particles, "antialiasing": fx.antialiasing},
            "layerHidden": self.layer_hidden, "layerLocked": self.layer_locked, "handleCenter": self.handle_center,
            "gridOpacity": self.grid_opacity as f64,
        })
    }

    fn save_gizmo_settings(&self) {
        if self.ephemeral {
            return;
        }
        let _ = zengine_core::files::write_text_file(
            self.project_root.join("Library").join("GizmoSettings.json"),
            &zengine_editor_core::json_dump(&self.gizmo_settings_json(), 2),
        );
    }

    // ------------------------------------------------------------------ batch

    /// `--execute-method Namespace.Class.Method`: runs a static method of the project's editor code. Exit code: the
    /// value passed to EditorApplication.Exit, else 0 (1 when the method is missing or throws, 2 without a
    /// project, 3 when the scripts do not compile).
    fn run_execute_method_batch(&mut self, project: &Path) -> i32 {
        self.batch = true;
        if project.as_os_str().is_empty() || !self.open_project(project) {
            log_error!("--execute-method requires --project <dir> pointing to a valid project");
            return 2;
        }
        let method = self.args.execute_method.clone();
        let code = self.execute_method(&method);
        let e = self.engine.clone();
        if e.scene_dirty() && code == 0 {
            log_info!("The open scene has unsaved changes made by the method (not saved)");
        }
        e.shutdown();
        self.has_project = false;
        code
    }

    /// Runs a static method of the open project's editor code (the body of `--execute-method`): 0, the code passed
    /// to EditorApplication.Exit, 1 when the method is missing or throws, 3 when the scripts do not compile.
    fn execute_method(&mut self, method: &str) -> i32 {
        let e = self.engine.clone();
        let mut code = 0;
        if !e.scripts_ok() {
            log_error!("Scripts have compile errors:\n{}", e.script_diagnostics());
            code = 3;
        } else {
            let r = self.script_call(&json!({"cmd": "executeMethod", "method": method}));
            self.run_deferred();
            if !jbool(&r, "ok", false) {
                let why = if r.is_object() { jstr(&r, "error", "?") } else { "no reply".into() };
                log_error!("--execute-method {method} failed: {why}");
                code = 1;
            } else {
                // EditorApplication.delayCall / update work queued by the method.
                for _ in 0..3 {
                    if self.exit_requested {
                        break;
                    }
                    self.script_call(&json!({"cmd": "editorTick"}));
                    self.run_deferred();
                }
                log_info!("--execute-method {method} finished");
            }
            if self.exit_code >= 0 {
                code = self.exit_code;
            }
        }
        code
    }

    /// A `[CustomEditor]` (or a property drawer) exists for the script class.
    fn has_managed_inspector(&mut self, script_type: &str) -> bool {
        let generation = self.engine.scripts().code_generation();
        let st = &mut self.editor_scripting;
        if generation != st.managed_inspector_gen {
            st.managed_inspector.clear();
            st.managed_inspector_multi.clear();
            st.managed_inspector_gen = generation;
        }
        if let Some(&v) = st.managed_inspector.get(script_type) {
            return v;
        }
        let r = if self.engine.scripts().ready() {
            self.script_call(&json!({"cmd": "inspectorInfo", "type": script_type}))
        } else {
            Json::Null
        };
        let custom = jbool(&r, "custom", false);
        self.editor_scripting.managed_inspector.insert(script_type.to_string(), custom);
        custom
    }

    /// The managed inspector of a ScriptComponent (`script`: the component id), drawn into the open GUI pass or the
    /// element of [`run_toolkit_gui`]: the selected objects carrying the same script are edited together.
    fn draw_managed_inspector(&mut self, script: ObjectId) {
        let generation = self.engine.scripts().code_generation();
        if generation != self.editor_scripting.managed_inspector_gen {
            self.editor_scripting.managed_inspector.clear();
            self.editor_scripting.managed_inspector_multi.clear();
            self.editor_scripting.managed_inspector_gen = generation;
        }
        let target = |scene: &zengine_scene::Scene, c: ObjectId| -> Option<(Json, String)> {
            let sc = scene.get_as::<ScriptComponent>(c)?;
            let go = scene.component_owner(c).unwrap_or(0);
            Some((json!({"comp": c, "go": go, "fields": sc.fields}), sc.script_type.clone()))
        };
        let (first, ty, owner) = {
            let scene = self.scene();
            let Some((first, ty)) = target(&scene, script) else { return };
            (first, ty, scene.component_owner(script).unwrap_or(0))
        };
        let allow_multi = self.editor_scripting.managed_inspector_multi.get(&ty).copied().unwrap_or(true);
        let mut others = Vec::new();
        if allow_multi && !self.extra_selection.is_empty() && owner != 0 && self.is_selected(owner) {
            let selection = self.selected_objects();
            let scene = self.scene();
            for &go in &selection {
                if go == owner {
                    continue;
                }
                let Some(o) = scene.get(go) else { continue };
                if let Some(t) = o.components().iter().find_map(|&c| {
                    scene.get_as::<ScriptComponent>(c).filter(|s| s.script_type == ty).and_then(|_| target(&scene, c))
                }) {
                    others.push(t.0);
                }
            }
        }
        let multi_sent = !others.is_empty();
        let fallback_first = multi_sent.then(|| first.clone());
        let mut targets = Vec::with_capacity(1 + others.len());
        targets.push(first);
        targets.extend(others);
        let mut cmd = json!({"cmd": "inspectorGUI", "type": ty, "targets": targets});
        self.sync_service_mirror();
        begin_gui_pass();
        let mut r = self.with_scripts_renderer(|a| a.engine.scripts().call(&cmd));
        if r.get("multi").and_then(Json::as_bool) == Some(false) {
            // An editor without [CanEditMultipleObjects]: cache so subsequent frames skip the failing multi call.
            self.editor_scripting.managed_inspector_multi.insert(ty, false);
            if let Some(first_only) = fallback_first {
                cmd["targets"] = json!([first_only]);
                r = self.with_scripts_renderer(|a| a.engine.scripts().call(&cmd));
            }
        } else if multi_sent {
            self.editor_scripting.managed_inspector_multi.entry(ty).or_insert(true);
        }
        end_gui_pass();
        if let Some(changes) = r.get("changes") {
            let changes = changes.clone();
            self.apply_script_changes(&changes);
        }
    }

    /// Field changes made by managed code (SerializedObject.ApplyModifiedProperties): `[{comp, fields}]`.
    fn apply_script_changes(&mut self, changes: &Json) {
        let Some(list) = changes.as_array() else { return };
        for ch in list {
            let comp = ch.get("comp").and_then(Json::as_u64).unwrap_or(0) as ObjectId;
            let Some(fields) = ch.get("fields").and_then(Json::as_object) else { continue };
            let handle = {
                let mut scene = self.scene_mut();
                let Some(dst) = scene.get_as_mut::<ScriptComponent>(comp) else { continue };
                if !dst.fields.is_object() {
                    dst.fields = Json::Object(Default::default());
                }
                for (name, value) in fields {
                    dst.fields[name.as_str()] = value.clone();
                }
                dst.managed_handle
            };
            if handle != 0 {
                for (name, value) in fields {
                    self.engine.scripts().apply_live_field(handle, name, value);
                }
            }
            self.mark_changed("Edit Script Field");
        }
    }

    /// Starts / ends the script GUI pass of a frame (OnSceneGUI, Handles, settings pages).
    fn begin_script_gui_pass(&mut self) {
        self.sync_service_mirror();
        begin_gui_pass();
    }
    fn end_script_gui_pass(&mut self) {
        end_gui_pass();
    }
}

pub fn install_editor_hooks(app: &mut EditorApp) {
    <EditorApp as EditorScriptingExt>::install_editor_hooks(app);
}
pub fn sync_service_mirror(app: &EditorApp) {
    <EditorApp as EditorScriptingExt>::sync_service_mirror(app);
}
pub fn script_call(app: &mut EditorApp, cmd: &Json) -> Json {
    <EditorApp as EditorScriptingExt>::script_call(app, cmd)
}
pub fn refresh_script_menus(app: &mut EditorApp) {
    <EditorApp as EditorScriptingExt>::refresh_script_menus(app);
}
pub fn invoke_script_menu(app: &mut EditorApp, path: &str, context_component: u32) -> bool {
    <EditorApp as EditorScriptingExt>::invoke_script_menu(app, path, context_component)
}
pub fn draw_script_menu_items(
    app: &mut EditorApp,
    prefix: &str,
    context_component: u32,
    separator_first: bool,
) -> bool {
    <EditorApp as EditorScriptingExt>::draw_script_menu_items(app, prefix, context_component, separator_first)
}
pub fn draw_script_top_menus(app: &mut EditorApp) {
    <EditorApp as EditorScriptingExt>::draw_script_top_menus(app);
}
pub fn run_pending_script_menus(app: &mut EditorApp) {
    <EditorApp as EditorScriptingExt>::run_pending_script_menus(app);
}
pub fn update_script_windows(app: &mut EditorApp) {
    <EditorApp as EditorScriptingExt>::update_script_windows(app);
}
pub fn draw_script_window_menu(app: &mut EditorApp) {
    <EditorApp as EditorScriptingExt>::draw_script_window_menu(app);
}
pub fn save_script_windows(app: &mut EditorApp) {
    <EditorApp as EditorScriptingExt>::save_script_windows(app);
}
pub fn restore_script_windows(app: &mut EditorApp) {
    <EditorApp as EditorScriptingExt>::restore_script_windows(app);
}
pub fn refresh_script_extras(app: &mut EditorApp) {
    <EditorApp as EditorScriptingExt>::refresh_script_extras(app);
}
pub fn refresh_custom_tools(app: &mut EditorApp) {
    <EditorApp as EditorScriptingExt>::refresh_custom_tools(app);
}
pub fn custom_tool_available(app: &EditorApp, type_name: &str) -> bool {
    <EditorApp as EditorScriptingExt>::custom_tool_available(app, type_name)
}
pub fn set_custom_tool(app: &mut EditorApp, type_name: &str) {
    <EditorApp as EditorScriptingExt>::set_custom_tool(app, type_name);
}
pub fn update_script_gizmos(app: &mut EditorApp) {
    <EditorApp as EditorScriptingExt>::update_script_gizmos(app);
}
pub fn draw_gizmo_menu(app: &mut EditorApp) {
    <EditorApp as EditorScriptingExt>::draw_gizmo_menu(app);
}
pub fn load_gizmo_settings(app: &mut EditorApp) {
    <EditorApp as EditorScriptingExt>::load_gizmo_settings(app);
}
pub fn gizmo_settings_json(app: &EditorApp) -> Json {
    <EditorApp as EditorScriptingExt>::gizmo_settings_json(app)
}
pub fn save_gizmo_settings(app: &mut EditorApp) {
    <EditorApp as EditorScriptingExt>::save_gizmo_settings(app);
}
pub fn run_execute_method_batch(app: &mut EditorApp, project: &Path) -> i32 {
    <EditorApp as EditorScriptingExt>::run_execute_method_batch(app, project)
}
pub fn execute_method(app: &mut EditorApp, method: &str) -> i32 {
    <EditorApp as EditorScriptingExt>::execute_method(app, method)
}
pub fn has_managed_inspector(app: &mut EditorApp, script_type: &str) -> bool {
    <EditorApp as EditorScriptingExt>::has_managed_inspector(app, script_type)
}
pub fn draw_managed_inspector(app: &mut EditorApp, script: ObjectId) {
    <EditorApp as EditorScriptingExt>::draw_managed_inspector(app, script);
}
pub fn apply_script_changes(app: &mut EditorApp, changes: &Json) {
    <EditorApp as EditorScriptingExt>::apply_script_changes(app, changes);
}
pub fn begin_script_gui_pass(app: &mut EditorApp) {
    <EditorApp as EditorScriptingExt>::begin_script_gui_pass(app);
}
pub fn end_script_gui_pass(app: &mut EditorApp) {
    <EditorApp as EditorScriptingExt>::end_script_gui_pass(app);
}
