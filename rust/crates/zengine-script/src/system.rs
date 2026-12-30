//! The script system: owns the managed runtime and drives script lifecycles. Port of `ScriptSystem.h/.cpp`.
//!
//! Managed code calls back into the engine (the [`NativeApi`] table) while a script message runs, and those
//! callbacks touch the scene and the script system again (`Instantiate` flushes pending scripts, `Destroy`,
//! `AddComponent`, ...). Two rules keep that sound:
//!
//! - every method takes `&self`; the state lives in `RefCell`s that are never borrowed across a managed call, so a
//!   native callback may call any method of the same `ScriptSystem` (through the engine's shared reference);
//! - the scene is passed as `&RefCell<Scene>` and is only borrowed between managed calls, so native callbacks
//!   borrow it themselves (`scene.borrow_mut()`).
//!
//! Scene listener: while playing, the system installs a [`SceneListener`] that queues added script components
//! (instantiated by [`ScriptSystem::flush_pending`], as in C++) and removed live instances. Unlike C++, a removed
//! instance gets OnDisable/OnDestroy after the removal ([`ScriptSystem::process_removed`], run at the start of every
//! per-frame entry point), because the scene is mutably borrowed while it notifies. To run OnDestroy while a
//! destroyed object still exists, call [`ScriptSystem::destroy_object_scripts`] before `Scene::flush_destroyed`.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::ffi::{CString, c_char};
use std::path::Path;
use std::rc::Rc;

use serde_json::json;
use zengine_core::{FastMap, FastSet, Json, ObjectId, log_error, log_info, log_warn};
use zengine_math::Vec3;
use zengine_scene::components::ScriptComponent;
use zengine_scene::{Scene, SceneListener};

use crate::interop::{ManagedApi, NativeApi, PhysicsMessage, ScriptMessage};
use crate::runtime::ManagedRuntime;

/// Inspector descriptor of one serialized script field (from `ManagedApi::describe_type`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScriptFieldInfo {
    pub name: String,
    /// int, float, bool, string, Vector2, Vector3, Vector4, Color, enum, ref, list, struct
    pub ty: String,
    /// Default value.
    pub value: Json,
    pub enum_names: Vec<String>,
    /// enum with \[Flags\]: the value of each name (the Inspector edits it as a mask).
    pub enum_flags: bool,
    pub enum_values: Vec<i64>,
    /// ref: managed type name (GameObject, Transform, script class...).
    pub ref_type: String,
    /// ref: the component types (native type names, script classes) that fit the field; empty: any object.
    pub ref_accepts: Vec<String>,
    /// asset: native asset type of the picker ("Tile", "AnimationClip", "ScriptableObject"...).
    pub asset_type: String,
    /// asset of type ScriptableObject: the field's class (assets of it or of a derived class fit).
    pub asset_class: String,
    pub has_range: bool,
    pub range_min: f32,
    pub range_max: f32,
    pub has_min: bool,
    pub min_value: f32,
    pub header: String,
    pub tooltip: String,
    /// \[Space\] height in pixels.
    pub space: f32,
    /// \[Multiline\]/\[TextArea\]: > 0 = multi-line text box.
    pub lines: i32,
    /// list: exactly one element schema.
    pub element: Vec<ScriptFieldInfo>,
    /// struct: nested field schemas.
    pub fields: Vec<ScriptFieldInfo>,
    /// Inspector attributes (\[LabelText\], \[ShowIf\], \[FoldoutGroup\]...): a JSON object, null without any.
    pub inspector: Json,
}

impl ScriptFieldInfo {
    pub fn from_json(f: &Json) -> Self {
        let s = |k: &str| f.get(k).and_then(|v| v.as_str()).unwrap_or("").to_owned();
        let num = |k: &str| f.get(k).and_then(|v| v.as_f64()).map(|v| v as f32);
        let mut fi = ScriptFieldInfo {
            name: s("name"),
            ty: s("type"),
            value: f.get("value").cloned().unwrap_or(Json::Null),
            ref_type: s("refType"),
            asset_type: s("assetType"),
            asset_class: s("assetClass"),
            header: s("header"),
            tooltip: s("tooltip"),
            space: num("space").unwrap_or(0.0),
            lines: f.get("lines").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
            enum_flags: f.get("flags").and_then(Json::as_bool).unwrap_or(false),
            inspector: f.get("inspector").filter(|v| v.is_object()).cloned().unwrap_or(Json::Null),
            ..Default::default()
        };
        if let Some(names) = f.get("enum").and_then(|v| v.as_array()) {
            fi.enum_names = names.iter().filter_map(|n| n.as_str().map(str::to_owned)).collect();
        }
        if let Some(names) = f.get("refAccepts").and_then(|v| v.as_array()) {
            fi.ref_accepts = names.iter().filter_map(|n| n.as_str().map(str::to_owned)).collect();
        }
        if let Some(values) = f.get("enumValues").and_then(|v| v.as_array()) {
            fi.enum_values = values.iter().filter_map(Json::as_i64).collect();
        }
        if f.get("min").is_some() && f.get("max").is_some() {
            fi.has_range = true;
            fi.range_min = num("min").unwrap_or(0.0);
            fi.range_max = num("max").unwrap_or(0.0);
        }
        if f.get("minValue").is_some() {
            fi.has_min = true;
            fi.min_value = num("minValue").unwrap_or(0.0);
        }
        if let Some(e) = f.get("element").filter(|e| e.is_object()) {
            fi.element.push(Self::from_json(e));
        }
        if let Some(list) = f.get("fields").and_then(|v| v.as_array()) {
            fi.fields = list.iter().map(Self::from_json).collect();
        }
        fi
    }
}

/// A physics contact or trigger event for the scripts of both objects (plain data: the engine converts
/// `zengine_physics::PhysicsEvent`, so this crate does not depend on the physics crate).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CollisionEvent {
    pub kind: PhysicsMessage,
    /// From the 2D world (OnCollisionEnter2D / OnTriggerEnter2D ...).
    pub is_2d: bool,
    pub a: ObjectId,
    pub b: ObjectId,
    /// Collider component ids of `a` and `b` (0 when unavailable).
    pub collider_a: ObjectId,
    pub collider_b: ObjectId,
    /// Contact normal as seen from `a`.
    pub normal: Vec3,
    pub point: Vec3,
    /// Velocity of `a` relative to `b`.
    pub relative_velocity: Vec3,
}

/// An animation event fired on a GameObject (fields of `zengine_anim::AnimationEvent`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnimationEventArgs<'a> {
    pub time: f32,
    pub function: &'a str,
    pub string_parameter: &'a str,
    pub float_parameter: f32,
    pub int_parameter: i32,
}

/// A UI event for a script listener (kind 0 = click, 1 = value changed with `value`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UiEvent {
    pub component: ObjectId,
    pub kind: i32,
    pub value: f32,
}

/// A C# ScriptableObject class of the loaded code (data assets, `.asset` files).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScriptableClass {
    /// Full class name.
    pub name: String,
    pub is_abstract: bool,
    /// Base classes up to (without) ScriptableObject, nearest first.
    pub bases: Vec<String>,
    /// \[CreateAssetMenu\]: Project window "Create" entry (menu path, default file name, order).
    pub menu: Option<(String, String, i32)>,
}

impl ScriptableClass {
    /// Whether assets of this class fit a field typed `class` (the class itself or a base class).
    pub fn is_a(&self, class: &str) -> bool {
        class.is_empty() || self.name == class || self.bases.iter().any(|b| b == class)
    }
}

/// The class an asset's `scriptType` names: the full name, or a short name ("EnemyDef" for "Game.EnemyDef") when only
/// one class has it. The same rule the scripts load assets with.
pub fn find_scriptable<'a>(classes: &'a [ScriptableClass], name: &str) -> Option<&'a ScriptableClass> {
    if name.is_empty() {
        return None;
    }
    if let Some(c) = classes.iter().find(|c| c.name == name) {
        return Some(c);
    }
    let short = |n: &'a str| n.rsplit(['.', '+']).next().unwrap_or(n);
    let mut found = classes.iter().filter(|c| short(&c.name) == name);
    match (found.next(), found.next()) {
        (Some(c), None) => Some(c),
        _ => None,
    }
}

#[derive(Clone, Debug, Default)]
struct TypeInfo {
    order: i32,
    execute_always: bool,
    disallow_multiple: bool,
    required: Vec<String>,
}

#[derive(Clone, Copy, Debug)]
struct EditInstance {
    handle: isize,
    awoken: bool,
    enabled_called: bool,
}

#[derive(Clone, Copy, Debug)]
struct RemovedInstance {
    handle: isize,
    awoken: bool,
    enabled_called: bool,
}

/// State shared with the scene listener.
#[derive(Default)]
struct Shared {
    pending: RefCell<Vec<ObjectId>>,
    removed: RefCell<Vec<RemovedInstance>>,
}

struct Listener {
    shared: Rc<Shared>,
}

impl SceneListener for Listener {
    fn on_component_added(&mut self, scene: &Scene, component: ObjectId) {
        if scene.get_as::<ScriptComponent>(component).is_some() {
            self.shared.pending.borrow_mut().push(component);
        }
    }
    fn on_component_removing(&mut self, scene: &Scene, component: ObjectId) {
        if let Some(sc) = scene.get_as::<ScriptComponent>(component)
            && sc.managed_handle != 0
        {
            self.shared.removed.borrow_mut().push(RemovedInstance {
                handle: sc.managed_handle,
                awoken: sc.awoken,
                enabled_called: sc.enabled_called,
            });
        }
    }
}

struct State {
    playing: bool,
    types: Rc<[String]>,
    descriptors: FastMap<String, Rc<[ScriptFieldInfo]>>,
    warned_missing: FastSet<String>,
    type_info: FastMap<String, TypeInfo>,
    scriptable: Rc<[ScriptableClass]>,
    order_overrides: BTreeMap<String, i32>,
    /// Bumped when execution orders change (settings, reloaded code).
    order_generation: u64,
    /// Script components in execution order, cached for `(scene uid, script family version, order generation)`.
    ordered: Rc<[ObjectId]>,
    ordered_key: Option<(u64, u64, u64)>,
    /// Cached `ManagedApi::message_mask` per script class name (cleared on assembly reload).
    type_masks: FastMap<String, i32>,
    /// Component -> edit-mode instance of an [ExecuteAlways] script.
    edit_instances: BTreeMap<ObjectId, EditInstance>,
    /// Handles destroyed without the scene at hand (code reload in edit mode): their components are reset the
    /// next time the scene is seen.
    stale_handles: FastSet<isize>,
    editor: bool,
    /// Editor assemblies compiled optimized ([`ScriptSystem::set_release_code`]).
    release_code: bool,
    code_generation: i32,
    after_scene_load_pending: bool,
    assembly_loaded: bool,
    /// Why the last [`ScriptSystem::load_assembly`] failed ("" after a successful load).
    load_error: String,
    hot_reloading: bool,
    previous_listener: Option<Box<dyn SceneListener>>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            playing: false,
            types: Rc::from(Vec::new()),
            descriptors: FastMap::default(),
            warned_missing: FastSet::default(),
            type_info: FastMap::default(),
            scriptable: Rc::from(Vec::new()),
            order_overrides: BTreeMap::new(),
            order_generation: 0,
            ordered: Rc::from([]),
            ordered_key: None,
            type_masks: FastMap::default(),
            edit_instances: BTreeMap::new(),
            stale_handles: FastSet::default(),
            editor: false,
            release_code: false,
            code_generation: 0,
            after_scene_load_pending: false,
            assembly_loaded: false,
            load_error: String::new(),
            hot_reloading: false,
            previous_listener: None,
        }
    }
}

/// Snapshot of a script component's lifecycle flags.
#[derive(Clone, Copy, Debug)]
struct Snap {
    owner: ObjectId,
    handle: isize,
    created: bool,
    awoken: bool,
    started: bool,
    enabled_called: bool,
    failed: bool,
    /// The owner is active in hierarchy (Awake may run).
    object_active: bool,
    /// enabled && active in hierarchy
    active: bool,
}

fn snap(scene: &RefCell<Scene>, id: ObjectId) -> Option<Snap> {
    let s = scene.borrow();
    let e = s.component(id)?;
    let sc = e.data.downcast_ref::<ScriptComponent>()?;
    let object_active = s.active_in_hierarchy(e.owner);
    Some(Snap {
        owner: e.owner,
        handle: sc.managed_handle,
        created: sc.created,
        awoken: sc.awoken,
        started: sc.started,
        enabled_called: sc.enabled_called,
        failed: sc.failed,
        object_active,
        active: e.enabled && object_active,
    })
}

fn with_sc<R>(scene: &RefCell<Scene>, id: ObjectId, f: impl FnOnce(&mut ScriptComponent) -> R) -> Option<R> {
    scene.borrow_mut().get_as_mut::<ScriptComponent>(id).map(f)
}

fn script_type_of(scene: &RefCell<Scene>, id: ObjectId) -> Option<String> {
    scene.borrow().get_as::<ScriptComponent>(id).map(|sc| sc.script_type.clone())
}

fn reset_flags(sc: &mut ScriptComponent) {
    sc.created = false;
    sc.awoken = false;
    sc.started = false;
    sc.enabled_called = false;
}

fn cstring(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_default()
}

fn parse(bytes: &[u8]) -> Json {
    serde_json::from_slice(bytes).unwrap_or(Json::Null)
}

/// Calls a "buffer filling" managed function, growing the buffer as needed.
fn fill_string(f: impl Fn(*mut c_char, i32) -> i32) -> Vec<u8> {
    let mut buf = vec![0u8; 2048];
    let mut n = f(buf.as_mut_ptr().cast(), buf.len() as i32);
    if n > buf.len() as i32 {
        buf = vec![0u8; n as usize + 1];
        n = f(buf.as_mut_ptr().cast(), buf.len() as i32);
    }
    buf.truncate(n.clamp(0, buf.len() as i32) as usize);
    buf
}

/// `invoke` of a managed message (no-op for a missing handle). Returns true when the managed side reported 1.
fn invoke(api: &ManagedApi, handle: isize, msg: ScriptMessage) -> bool {
    match api.invoke {
        // SAFETY: managed entry point; the handle came from create_script.
        Some(f) if handle != 0 => unsafe { f(handle, msg as i32) != 0 },
        _ => false,
    }
}

fn destroy_script(api: &ManagedApi, handle: isize) {
    if let Some(f) = api.destroy_script {
        // SAFETY: managed entry point; the handle came from create_script and is released here.
        unsafe { f(handle) };
    }
}

/// [`ScriptSystem::compile_project`] through a copy of the managed function table, for callers on another thread
/// (the engine's background compilation: Roslyn runs on a worker thread while the main thread keeps going).
pub fn compile_project_with(
    api: &ManagedApi,
    project_root: &Path,
    out_dir: &Path,
    platform: &str,
    defines: &[String],
) -> Result<String, String> {
    let Some(f) = api.compile_project else { return Err("ZEngine.dll is too old (no CompileProject)".into()) };
    // Several local players may start together. Serialize Roslyn writes only for their shared role cache.
    let _writer = if out_dir == crate::player_script_dir(project_root, false)
        || out_dir == crate::player_script_dir(project_root, true)
    {
        let lock = out_dir.with_extension("lock");
        let error = |e| format!("Cannot lock {}: {e}", lock.display());
        std::fs::create_dir_all(out_dir).map_err(error)?;
        let file = std::fs::File::options().write(true).create(true).truncate(false).open(&lock).map_err(error)?;
        file.lock().map_err(error)?;
        Some(file)
    } else {
        None
    };
    let opts = json!({"projectRoot": project_root.to_string_lossy(), "outDir": out_dir.to_string_lossy(),
        "platform": platform, "defines": defines});
    let input = cstring(&opts.to_string());
    let mut diag = vec![0u8; 64 * 1024];
    // SAFETY: NUL-terminated options; the diagnostics buffer holds `len` bytes.
    let ok = unsafe { f(input.as_ptr(), diag.as_mut_ptr().cast(), diag.len() as i32) };
    let bytes = diag.split_once(|&b| b == 0).map_or(diag.as_slice(), |(bytes, _)| bytes);
    let text = String::from_utf8_lossy(bytes).into_owned();
    if ok != 0 { Ok(text) } else { Err(text) }
}

/// Every error and warning of the last compilation into `out_dir`, errors first, from its manifest
/// (`Assemblies.json`; the text [`compile_project_with`] returns is capped): `{file, line, col, endLine, endCol,
/// severity, id, message, assembly}`, with 0 for the position of messages without a location. Assemblies reused
/// unchanged keep the warnings of the compilation that built them. `None` without a manifest.
pub fn compile_diagnostics(out_dir: &Path) -> Option<Vec<Json>> {
    let text = zengine_core::files::read_text_file(out_dir.join("Assemblies.json")).ok()?;
    let doc: Json = serde_json::from_str(&text).ok()?;
    let mut all: Vec<Json> = doc.get("diagnostics").and_then(Json::as_array).cloned().unwrap_or_default();
    for a in doc.get("assemblies").and_then(Json::as_array).into_iter().flatten() {
        all.extend(a.get("diagnostics").and_then(Json::as_array).into_iter().flatten().cloned());
    }
    let is_error = |d: &Json| d.get("severity").and_then(Json::as_str) == Some("error");
    let (mut errors, warnings): (Vec<Json>, Vec<Json>) = all.into_iter().partition(is_error);
    errors.extend(warnings);
    Some(errors)
}

/// The diagnostics of a compilation that ended with `ok` and the host text `text` ([`compile_diagnostics`]); a failure
/// the manifest does not explain (the compiled code could not be loaded, the compiler crashed, no .NET runtime) adds
/// one error carrying the text.
pub fn compile_result_diagnostics(out_dir: &Path, ok: bool, text: &str) -> Vec<Json> {
    let mut list = compile_diagnostics(out_dir).unwrap_or_default();
    let has_error = list.iter().any(|d| d.get("severity").and_then(Json::as_str) == Some("error"));
    if !ok && !has_error {
        let message =
            if text.trim().is_empty() { "the compiler reported failure without diagnostics" } else { text.trim() };
        list.insert(
            0,
            json!({"file": "", "line": 0, "col": 0, "endLine": 0, "endCol": 0, "severity": "error",
                   "id": "ZENGINE0000", "message": message, "assembly": ""}),
        );
    }
    if ok {
        // A stale manifest of an earlier, failed compilation.
        list.retain(|d| d.get("severity").and_then(Json::as_str) != Some("error"));
    }
    list
}

/// [`ScriptSystem::call`] through a copy of the managed function table, for callers that cannot reach the script
/// system (asset database hooks, which must be `Send`). Null when unavailable or the reply is not JSON.
pub fn call_managed(api: &ManagedApi, command: &Json) -> Json {
    let Some(f) = api.call else { return Json::Null };
    let input = cstring(&command.to_string());
    let mut buf = vec![0u8; 16 * 1024];
    // SAFETY: NUL-terminated input; the reply buffer holds `len` bytes.
    let mut n = unsafe { f(input.as_ptr(), buf.as_mut_ptr().cast(), buf.len() as i32) };
    if n >= buf.len() as i32 {
        buf = vec![0u8; n as usize + 1];
        // SAFETY: as above.
        n = unsafe { f(c"{\"cmd\":\"fetch\"}".as_ptr(), buf.as_mut_ptr().cast(), buf.len() as i32) };
    }
    parse(&buf[..n.clamp(0, buf.len() as i32) as usize])
}

/// Owns the managed runtime and drives the script lifecycles (see the module docs for the borrowing rules).
pub struct ScriptSystem {
    runtime: RefCell<ManagedRuntime>,
    st: RefCell<State>,
    shared: Rc<Shared>,
    /// Reply buffer of [`ScriptSystem::call`] (reused; nested calls use their own).
    call_buffer: Cell<Vec<u8>>,
    /// Reusable handle batch buffer for `ManagedApi::invoke_batch` (reentrant calls use their own).
    batch_handles: Cell<Vec<isize>>,
}

impl Default for ScriptSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl ScriptSystem {
    pub fn new() -> Self {
        Self {
            runtime: RefCell::new(ManagedRuntime::new()),
            st: RefCell::new(State::default()),
            shared: Rc::new(Shared::default()),
            call_buffer: Cell::new(Vec::new()),
            batch_handles: Cell::new(Vec::new()),
        }
    }

    // ------------------------------------------------------------------ runtime

    /// Starts the managed runtime from `managed_dir` (ZEngine.dll + runtimeconfig) with the engine's native
    /// function table. This is the seam to the engine: it builds the [`NativeApi`] (its port of ScriptBridge) and
    /// passes it here, as the C++ engine passes `MakeNativeApi()`.
    pub fn initialize(&self, managed_dir: &Path, native_api: &NativeApi) -> bool {
        let ok = self.runtime.borrow_mut().start(managed_dir, native_api).is_ok();
        if ok && self.release_code() {
            self.set_release_code(true);
        }
        ok
    }

    pub fn shutdown(&self) {
        // The runtime is taken out while managed shutdown runs (managed code may still call back).
        let mut rt = self.runtime.replace(ManagedRuntime::new());
        rt.shutdown();
        *self.runtime.borrow_mut() = rt;
        let mut st = self.st.borrow_mut();
        st.types = Rc::from(Vec::new());
        st.scriptable = Rc::from(Vec::new());
        st.descriptors.clear();
        st.type_masks.clear();
    }

    pub fn ready(&self) -> bool {
        self.runtime.borrow().is_running()
    }

    /// The managed function table while the runtime runs.
    pub fn managed_api(&self) -> Option<ManagedApi> {
        let rt = self.runtime.borrow();
        if rt.is_running() { rt.api().copied() } else { None }
    }

    pub fn managed_dir(&self) -> std::path::PathBuf {
        self.runtime.borrow().managed_dir().to_path_buf()
    }

    // ------------------------------------------------------------------ settings

    pub fn set_execution_order(&self, overrides: &BTreeMap<String, i32>) {
        let mut st = self.st.borrow_mut();
        if *overrides == st.order_overrides {
            return; // called every editor frame
        }
        st.order_generation += 1;
        st.order_overrides = overrides.clone();
    }
    pub fn set_editor(&self, editor: bool) {
        self.st.borrow_mut().editor = editor;
    }
    pub fn is_editor(&self) -> bool {
        self.st.borrow().editor
    }
    /// Code optimization of the editor's script assemblies (the reference editor's Debug / Release switch): Release
    /// lets the JIT optimize them, Debug keeps them debuggable. Takes effect with the next compilation (player builds
    /// are always optimized).
    pub fn set_release_code(&self, release: bool) {
        self.st.borrow_mut().release_code = release;
        if self.ready() {
            self.call(&json!({"cmd": "codeOptimization", "release": release}));
        }
    }
    pub fn release_code(&self) -> bool {
        self.st.borrow().release_code
    }
    /// Changes every time script code is loaded or unloaded (editor caches of menus, windows, inspectors).
    pub fn code_generation(&self) -> i32 {
        self.st.borrow().code_generation
    }
    pub fn playing(&self) -> bool {
        self.st.borrow().playing
    }

    pub fn executes_always(&self, ty: &str) -> bool {
        self.st.borrow().type_info.get(ty).is_some_and(|t| t.execute_always)
    }
    pub fn disallows_multiple(&self, ty: &str) -> bool {
        self.st.borrow().type_info.get(ty).is_some_and(|t| t.disallow_multiple)
    }
    /// Native type or script class names of \[RequireComponent\].
    pub fn required_components(&self, ty: &str) -> Vec<String> {
        self.st.borrow().type_info.get(ty).map(|t| t.required.clone()).unwrap_or_default()
    }
    /// Override, else \[DefaultExecutionOrder\], else 0.
    pub fn execution_order(&self, ty: &str) -> i32 {
        let st = self.st.borrow();
        st.order_overrides.get(ty).copied().unwrap_or_else(|| st.type_info.get(ty).map_or(0, |t| t.order))
    }
    pub fn default_execution_order(&self, ty: &str) -> i32 {
        self.st.borrow().type_info.get(ty).map_or(0, |t| t.order)
    }

    // ------------------------------------------------------------------ JSON commands

    /// Generic JSON command (`ManagedApi::call`); null when unavailable or the reply is not JSON.
    pub fn call(&self, command: &Json) -> Json {
        let Some(f) = self.managed_api().and_then(|a| a.call) else { return Json::Null };
        let input = cstring(&command.to_string());
        // The reply buffer is kept between calls; a call made while another one runs (managed code calling back into
        // the engine) finds it taken and uses its own.
        let mut buf = self.call_buffer.take();
        if buf.len() < 16 * 1024 {
            buf.resize(16 * 1024, 0);
        }
        // SAFETY: NUL-terminated input; the reply buffer holds `len` bytes.
        let mut n = unsafe { f(input.as_ptr(), buf.as_mut_ptr().cast(), buf.len() as i32) };
        if n >= buf.len() as i32 {
            // Fetch the same reply again with room for it.
            buf.resize(n as usize + 1, 0);
            // SAFETY: as above.
            n = unsafe { f(c"{\"cmd\":\"fetch\"}".as_ptr(), buf.as_mut_ptr().cast(), buf.len() as i32) };
        }
        let j = parse(&buf[..n.clamp(0, buf.len() as i32) as usize]);
        self.call_buffer.set(buf);
        j
    }

    /// Per-frame managed work (`ManagedApi::frame_update`): 0 = input actions and the ECS initialization group (before
    /// Update), 1 = timelines / playables, 2 = the ECS fixed step group (after FixedUpdate), 3 = the ECS simulation group
    /// (after Update), 4 = the ECS presentation group (before LateUpdate), 5/6 = fixed/end-of-frame coroutines.
    pub fn frame_update(&self, phase: i32, dt: f32) {
        let Some(api) = self.managed_api() else { return };
        match api.frame_update {
            // SAFETY: managed entry point.
            Some(f) => unsafe { f(phase, dt) },
            None if phase == 0 => {
                self.call(&json!({"cmd": "inputUpdate"}));
            }
            None if phase == 1 => {
                self.call(&json!({"cmd": "playablesUpdate", "dt": dt}));
            }
            None => {}
        }
    }

    /// Code lifecycle / mode transition callbacks (\[OnCodeLoaded\], \[OnEnteringPlayMode\], ...).
    pub fn lifecycle(&self, event: &str) {
        let run = {
            let st = self.st.borrow();
            !st.types.is_empty() || st.assembly_loaded
        };
        if run {
            self.call(&json!({"cmd": "lifecycle", "event": event}));
        }
    }

    fn run_runtime_init(&self, load_type: i32) {
        self.call(&json!({"cmd": "runtimeInit", "loadType": load_type}));
    }

    /// Test runner command (`ManagedApi::test_command`); null JSON when unavailable.
    pub fn test_command(&self, command: &Json) -> Json {
        let Some(f) = self.managed_api().and_then(|a| a.test_command) else { return Json::Null };
        let input = cstring(&command.to_string());
        let mut buf = vec![0u8; 16 * 1024];
        // SAFETY: NUL-terminated input; the reply buffer holds `len` bytes.
        let mut n = unsafe { f(input.as_ptr(), buf.as_mut_ptr().cast(), buf.len() as i32) };
        if n >= buf.len() as i32 {
            // The reply did not fit: fetch it again (commands like "step" must not run twice).
            buf = vec![0u8; n as usize + 1];
            // SAFETY: as above.
            n = unsafe { f(c"{\"cmd\":\"fetch\"}".as_ptr(), buf.as_mut_ptr().cast(), buf.len() as i32) };
        }
        parse(&buf[..n.clamp(0, buf.len() as i32) as usize])
    }

    /// `ManagedApi::editor_tick`: `Some({"windows":[...]})`, `Some(null)` when no script windows are open, `None`
    /// when the managed code has no direct entry point (use the "editorTick" command then).
    pub fn editor_tick(&self, flags: i32) -> Option<Json> {
        let f = self.managed_api()?.editor_tick?;
        let mut buf = self.call_buffer.take();
        if buf.len() < 8192 {
            buf.resize(8192, 0);
        }
        // SAFETY: the reply buffer holds `len` bytes.
        let n = unsafe { f(flags, buf.as_mut_ptr().cast(), buf.len() as i32) };
        let res = if n <= 0 {
            Some(Json::Null)
        } else if (n as usize) < buf.len() {
            Some(parse(&buf[..n as usize]))
        } else {
            None
        };
        self.call_buffer.set(buf);
        Some(res.unwrap_or_else(|| self.call(&json!({"cmd": "fetch"}))))
    }

    /// An animation event on the scripts of `go` (`ManagedApi::animation_event`, JSON fallback for older managed
    /// code).
    pub fn send_animation_event(&self, go: ObjectId, e: &AnimationEventArgs<'_>) {
        let Some(api) = self.managed_api() else { return };
        if let Some(f) = api.animation_event {
            let function = cstring(e.function);
            let sp = cstring(e.string_parameter);
            // SAFETY: NUL-terminated strings valid for the call.
            unsafe { f(go, function.as_ptr(), sp.as_ptr(), e.float_parameter, e.int_parameter, e.time) };
            return;
        }
        self.call(&json!({"cmd": "animationEvent", "go": go, "time": e.time, "function": e.function,
            "string": e.string_parameter, "float": e.float_parameter, "int": e.int_parameter}));
    }

    // ------------------------------------------------------------------ user assemblies

    /// Compilation without loading, e.g. for a player build: platform "Editor" or "WindowsStandalone64". Compiles
    /// every script assembly of the project (Assets/**/*.cs split by .asmdef files) into `out_dir` with Roslyn inside
    /// the managed runtime. Returns the diagnostics (warnings on success, errors on failure).
    pub fn compile_project(
        &self,
        project_root: &Path,
        out_dir: &Path,
        platform: &str,
        defines: &[String],
    ) -> Result<String, String> {
        let Some(api) = self.managed_api() else { return Err("managed runtime is not running".into()) };
        compile_project_with(&api, project_root, out_dir, platform, defines)
    }

    /// Compiles every script assembly of the project into the folder of `out_dll` (Assembly-CSharp.dll + one dll per
    /// assembly definition + Assemblies.json), then loads them.
    pub fn compile_and_load(&self, project_root: &Path, out_dll: &Path, defines: &[String]) -> Result<String, String> {
        self.compile_and_load_for(project_root, out_dll, "Editor", defines)
    }

    /// Compile and load using the requested player or editor platform.
    pub fn compile_and_load_for(
        &self,
        project_root: &Path,
        out_dll: &Path,
        platform: &str,
        defines: &[String],
    ) -> Result<String, String> {
        if self.playing() {
            return Err("cannot recompile scripts while playing".into());
        }
        let dir = out_dll.parent().unwrap_or(Path::new(""));
        let diag = self.compile_project(project_root, dir, platform, defines)?;
        if self.load_assembly(out_dll, true) { Ok(diag) } else { Err(self.with_load_error(diag)) }
    }

    /// Why the last [`Self::load_assembly`] failed ("" after a successful load).
    pub fn last_load_error(&self) -> String {
        self.st.borrow().load_error.clone()
    }

    /// Compiler diagnostics (warnings) followed by the reason the compiled code could not be loaded.
    pub fn with_load_error(&self, diag: String) -> String {
        let reason = format!("Scripts compiled, but loading them failed: {}", self.last_load_error());
        if diag.trim().is_empty() { reason } else { format!("{diag}\n{reason}") }
    }

    /// Play mode reload: compiles, then replaces every running instance with one of the new code, carrying over its
    /// serialized fields. Returns the diagnostics as an error (old code untouched) when compilation fails.
    pub fn hot_reload(
        &self,
        scene: &RefCell<Scene>,
        project_root: &Path,
        out_dll: &Path,
        defines: &[String],
    ) -> Result<String, String> {
        self.hot_reload_for(scene, project_root, out_dll, "Editor", defines)
    }

    /// Reload without switching the platform or role of a source run.
    pub fn hot_reload_for(
        &self,
        scene: &RefCell<Scene>,
        project_root: &Path,
        out_dll: &Path,
        platform: &str,
        defines: &[String],
    ) -> Result<String, String> {
        if !self.playing() {
            return self.compile_and_load_for(project_root, out_dll, platform, defines);
        }
        let dir = out_dll.parent().unwrap_or(Path::new(""));
        let diag = self.compile_project(project_root, dir, platform, defines)?;
        let Some(api) = self.managed_api() else { return Err(diag) };
        self.process_removed();

        self.lifecycle("codeDeinitializing"); // before the live objects are backed up
        self.st.borrow_mut().hot_reloading = true;
        // Serialize and tear down the running instances (OnDisable, no OnDestroy: the objects live on).
        struct Saved {
            comp: ObjectId,
            handle: isize,
            fields: Json,
            awoken: bool,
            started: bool,
            enabled: bool,
        }
        let mut saved = Vec::new();
        let mut save_handles = Vec::new();
        let mut disable_handles = Vec::new();
        for &id in self.ordered_scripts(scene).iter() {
            let Some(s) = snap(scene, id) else { continue };
            if s.handle == 0 {
                with_sc(scene, id, |sc| sc.failed = false); // retried with the new code below
                continue;
            }
            save_handles.push(s.handle as i64);
            if s.enabled_called {
                disable_handles.push(s.handle);
            }
            saved.push(Saved {
                comp: id,
                handle: s.handle,
                fields: Json::Null,
                awoken: s.awoken,
                started: s.started,
                enabled: s.enabled_called,
            });
        }
        if !save_handles.is_empty()
            && let Json::Array(arr) = self.call(&json!({"cmd": "hotReloadSave", "handles": save_handles}))
        {
            for (entry, val) in saved.iter_mut().zip(arr) {
                entry.fields = val;
            }
        }
        if !disable_handles.is_empty() {
            if let Some(batch) = api.invoke_batch {
                // SAFETY: managed entry point; `disable_handles` is valid for its length.
                unsafe {
                    batch(disable_handles.as_ptr(), disable_handles.len() as i32, ScriptMessage::OnDisable as i32)
                };
            } else {
                for &h in &disable_handles {
                    invoke(&api, h, ScriptMessage::OnDisable);
                }
            }
        }
        for s in &saved {
            destroy_script(&api, s.handle);
            with_sc(scene, s.comp, |sc| {
                sc.managed_handle = 0;
                reset_flags(sc);
            });
        }

        self.load_assembly(out_dll, false);
        self.st.borrow_mut().hot_reloading = false;
        let Some(api) = self.managed_api() else { return Ok(diag) };

        // Recreate with the saved state, then re-enable. Awake/Start already ran for these objects.
        let mut restore_items = Vec::new();
        for s in &saved {
            let Some(snapshot) = snap(scene, s.comp) else { continue };
            let Some(ty) = script_type_of(scene, s.comp) else { continue };
            let t = cstring(&ty);
            // SAFETY: managed entry point with a NUL-terminated type name.
            let h = api.create_script.map_or(0, |f| unsafe { f(snapshot.owner, s.comp, t.as_ptr()) });
            if h == 0 {
                with_sc(scene, s.comp, |sc| sc.failed = true);
                let name = scene.borrow().get(snapshot.owner).map(|g| g.name.clone()).unwrap_or_default();
                log_warn!("Script class '{ty}' no longer exists; its instance on '{name}' was removed");
                continue;
            }
            let mask = self.type_mask_for(&api, &ty, h);
            with_sc(scene, s.comp, |sc| {
                sc.managed_handle = h;
                sc.message_mask = mask;
                sc.created = true;
                sc.awoken = s.awoken;
                sc.started = s.started;
            });
            if s.fields.as_object().is_some_and(|o| !o.is_empty()) {
                restore_items.push(json!({"h": h as i64, "f": s.fields}));
            }
        }
        if !restore_items.is_empty() {
            let _ = self.call(&json!({"cmd": "hotReloadRestore", "items": restore_items}));
        }
        let mut enable_handles = Vec::new();
        for s in &saved {
            let Some(snapshot) = snap(scene, s.comp) else { continue };
            if !snapshot.created || !s.enabled {
                continue;
            }
            if snapshot.active {
                with_sc(scene, s.comp, |sc| sc.enabled_called = true);
                enable_handles.push(snapshot.handle);
            }
        }
        if !enable_handles.is_empty() {
            if let Some(batch) = api.invoke_batch {
                // SAFETY: managed entry point; `enable_handles` is valid for its length.
                unsafe { batch(enable_handles.as_ptr(), enable_handles.len() as i32, ScriptMessage::OnEnable as i32) };
            } else {
                for &h in &enable_handles {
                    invoke(&api, h, ScriptMessage::OnEnable);
                }
            }
        }
        self.lifecycle("codeInitializing"); // objects are restored
        self.prepare(scene); // scripts that could not be created before (e.g. their class was just added)
        Ok(diag)
    }

    /// Loads a compiled script assembly into the managed runtime (a collectible load context; the previous one is
    /// unloaded). `initialize` = false defers \[OnCodeInitializing\] (hot reload calls it after restoring the
    /// instances). Edit-mode instances belong to the old code and are torn down first.
    pub fn load_assembly(&self, dll: &Path, initialize: bool) -> bool {
        let Some(api) = self.managed_api() else {
            let reason = "the .NET runtime is not running (see the error at startup)";
            log_error!("Failed to load script assembly '{}': {reason}", dll.display());
            self.st.borrow_mut().load_error = reason.into();
            return false;
        };
        let (loaded, hot) = {
            let st = self.st.borrow();
            (st.assembly_loaded, st.hot_reloading)
        };
        if loaded && !hot {
            self.lifecycle("codeDeinitializing");
        }
        self.drop_edit_instances();
        if loaded {
            self.lifecycle("codeUnloading");
        }
        let p = dll.to_string_lossy().into_owned();
        let path = cstring(&p);
        // SAFETY: managed entry point; NUL-terminated path.
        let ok = api.load_scripts.is_some_and(|f| unsafe { f(path.as_ptr()) } != 0);
        self.refresh_types();
        let load_error = if ok {
            String::new()
        } else if api.load_scripts.is_none() {
            "ZEngine.dll is too old (no LoadScripts)".into()
        } else {
            // The managed side also logged it, with the full exception.
            let r = self.call(&json!({"cmd": "loadError"}));
            match r.get("error").and_then(Json::as_str).map(str::trim) {
                Some(e) if !e.is_empty() => e.lines().next().unwrap_or(e).to_owned(),
                _ => "the managed runtime reported no reason".into(),
            }
        };
        if ok {
            let count = self.st.borrow().types.len();
            log_info!("Loaded script assembly '{p}': {count} behaviour type(s)");
        } else {
            log_error!("Failed to load script assembly '{p}': {load_error}");
        }
        {
            let mut st = self.st.borrow_mut();
            st.load_error = load_error;
            st.assembly_loaded = ok;
            st.code_generation += 1;
        }
        if ok {
            self.lifecycle("codeLoaded");
        }
        if ok && initialize {
            self.lifecycle("codeInitializing");
        }
        ok
    }

    pub fn unload_assembly(&self) {
        let Some(api) = self.managed_api() else { return };
        let loaded = self.st.borrow().assembly_loaded;
        if loaded {
            self.lifecycle("codeDeinitializing");
        }
        self.drop_edit_instances();
        if loaded {
            self.lifecycle("codeUnloading");
        }
        {
            let mut st = self.st.borrow_mut();
            st.assembly_loaded = false;
            st.code_generation += 1;
        }
        if let Some(f) = api.unload_scripts {
            // SAFETY: managed entry point.
            unsafe { f() };
        }
        let mut st = self.st.borrow_mut();
        st.types = Rc::from(Vec::new());
        st.scriptable = Rc::from(Vec::new());
        st.descriptors.clear();
        st.type_masks.clear();
    }

    fn refresh_types(&self) {
        {
            let mut st = self.st.borrow_mut();
            st.order_generation += 1; // [DefaultExecutionOrder] may have changed with the code
            st.types = Rc::from(Vec::new());
            st.descriptors.clear();
            st.type_masks.clear();
            st.warned_missing.clear();
        }
        let Some(_) = self.managed_api() else { return };
        let meta = self.call(&json!({"cmd": "assemblyMeta"}));
        let mut types: Vec<String> = Vec::new();
        let mut type_info = FastMap::default();
        if let Some(Json::Array(list)) = meta.get("typeInfo") {
            for t in list {
                let name = t.get("name").and_then(|n| n.as_str()).unwrap_or("").to_owned();
                let strings = t.get("requires").and_then(|r| r.as_array());
                let ti = TypeInfo {
                    order: t.get("order").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
                    execute_always: t.get("executeAlways").and_then(|v| v.as_bool()).unwrap_or(false),
                    disallow_multiple: t.get("disallowMultiple").and_then(|v| v.as_bool()).unwrap_or(false),
                    required: strings
                        .map(|r| r.iter().filter_map(|s| s.as_str().map(str::to_owned)).collect())
                        .unwrap_or_default(),
                };
                if !name.is_empty() {
                    types.push(name.clone());
                }
                type_info.insert(name, ti);
            }
        }
        types.sort();
        let mut scriptable = Vec::new();
        if let Some(Json::Array(list)) = meta.get("scriptable") {
            for t in list {
                let s = |k: &str| t.get(k).and_then(Json::as_str).unwrap_or("").to_owned();
                let menu = t.get("menu").filter(|m| m.is_object()).map(|m| {
                    let ms = |k: &str| m.get(k).and_then(Json::as_str).unwrap_or("").to_owned();
                    (ms("menuName"), ms("fileName"), m.get("order").and_then(Json::as_i64).unwrap_or(0) as i32)
                });
                scriptable.push(ScriptableClass {
                    name: s("name"),
                    is_abstract: t.get("abstract").and_then(Json::as_bool).unwrap_or(false),
                    bases: t
                        .get("bases")
                        .and_then(Json::as_array)
                        .map(|b| b.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect())
                        .unwrap_or_default(),
                    menu,
                });
            }
        }
        let mut st = self.st.borrow_mut();
        st.types = Rc::from(types);
        st.type_info = type_info;
        st.scriptable = Rc::from(scriptable);
    }

    /// ScriptableObject classes of the loaded code, sorted by name.
    pub fn scriptable_classes(&self) -> Rc<[ScriptableClass]> {
        self.st.borrow().scriptable.clone()
    }

    /// A ScriptableObject class by full name or unique short name (see [`find_scriptable`]).
    pub fn scriptable_class(&self, name: &str) -> Option<ScriptableClass> {
        find_scriptable(&self.st.borrow().scriptable, name).cloned()
    }

    /// File content of a new `.asset` of a ScriptableObject class, with the class's default field values (None for
    /// unknown or abstract classes).
    pub fn new_scriptable_json(&self, class: &str) -> Option<String> {
        let r = self.call(&json!({"cmd": "newScriptable", "type": class}));
        r.get("json").and_then(Json::as_str).filter(|s| !s.is_empty()).map(str::to_owned)
    }

    /// A ScriptableObject asset file changed: instances loaded from it take the new field values.
    pub fn scriptable_changed(&self, guid: &str) {
        if self.managed_api().is_some() {
            self.call(&json!({"cmd": "scriptableChanged", "guid": guid}));
        }
    }

    /// MonoBehaviour classes of the loaded code, sorted.
    pub fn script_types(&self) -> Rc<[String]> {
        self.st.borrow().types.clone()
    }

    pub fn has_type(&self, name: &str) -> bool {
        self.st.borrow().types.iter().any(|t| t == name)
    }

    /// Field descriptors with default values for a script class (cached until the code changes).
    pub fn describe(&self, type_name: &str) -> Rc<[ScriptFieldInfo]> {
        if let Some(d) = self.st.borrow().descriptors.get(type_name) {
            return d.clone();
        }
        let mut out = Vec::new();
        if let Some(f) = self.managed_api().and_then(|a| a.describe_type) {
            let name = cstring(type_name);
            // SAFETY: NUL-terminated name; the buffer holds `cap` bytes.
            let json = fill_string(|b, c| unsafe { f(name.as_ptr(), b, c) });
            if let Json::Array(a) = parse(&json) {
                out = a.iter().map(ScriptFieldInfo::from_json).collect();
            }
        }
        let d: Rc<[ScriptFieldInfo]> = Rc::from(out);
        self.st.borrow_mut().descriptors.insert(type_name.to_owned(), d.clone());
        d
    }

    // ------------------------------------------------------------------ edit mode ([ExecuteAlways])

    /// Creates/enables/updates edit-mode instances of \[ExecuteAlways\] scripts.
    pub fn edit_update(&self, scene: &RefCell<Scene>) {
        let Some(api) = self.managed_api() else { return };
        if self.playing() {
            return;
        }
        {
            let st = self.st.borrow();
            if st.edit_instances.is_empty() && !st.type_info.values().any(|t| t.execute_always) {
                return;
            }
        }
        self.reset_stale(scene);
        // Instances whose component vanished (deleted object, scene change) or whose class no longer runs in edit mode.
        let instances: Vec<(ObjectId, EditInstance)> =
            self.st.borrow().edit_instances.iter().map(|(k, v)| (*k, *v)).collect();
        for (id, inst) in instances {
            let (current, keep) = {
                let s = scene.borrow();
                let st = self.st.borrow();
                match s.get_as::<ScriptComponent>(id) {
                    Some(sc) if sc.managed_handle == inst.handle => {
                        let runs = st.type_info.get(&sc.script_type).is_some_and(|t| t.execute_always);
                        (true, runs)
                    }
                    _ => (false, false),
                }
            };
            if keep {
                continue;
            }
            if current {
                self.destroy_instance(scene, id);
            } else {
                invoke(&api, inst.handle, ScriptMessage::OnDisable);
                invoke(&api, inst.handle, ScriptMessage::OnDestroy);
                destroy_script(&api, inst.handle);
            }
            self.st.borrow_mut().edit_instances.remove(&id);
        }
        let ordered = self.ordered_scripts(scene);
        let ids: Vec<ObjectId> = {
            let s = scene.borrow();
            let st = self.st.borrow();
            ordered
                .iter()
                .copied()
                .filter(|&id| {
                    s.get_as::<ScriptComponent>(id)
                        .is_some_and(|sc| st.type_info.get(&sc.script_type).is_some_and(|t| t.execute_always))
                })
                .collect()
        };
        if ids.is_empty() {
            return;
        }
        for &id in &ids {
            let Some(s) = snap(scene, id) else { continue };
            if !s.created && !s.failed && s.active {
                self.create_instance(scene, id);
                if let Some(s) = snap(scene, id).filter(|s| s.created) {
                    self.st
                        .borrow_mut()
                        .edit_instances
                        .insert(id, EditInstance { handle: s.handle, awoken: false, enabled_called: false });
                }
            }
        }
        for &id in &ids {
            self.awake_and_enable(scene, &api, id);
        }
        for &id in &ids {
            if let Some(s) = snap(scene, id)
                && s.created
                && !s.started
                && s.enabled_called
            {
                with_sc(scene, id, |sc| sc.started = true);
                invoke(&api, s.handle, ScriptMessage::Start);
            }
        }
        for msg in [ScriptMessage::Update, ScriptMessage::LateUpdate] {
            let bit = 1i32 << msg as i32;
            let mut handles = self.batch_handles.take();
            handles.clear();
            {
                let s = scene.borrow();
                for &id in &ids {
                    if let Some(e) = s.component(id)
                        && e.enabled
                        && let Some(sc) = e.data.downcast_ref::<ScriptComponent>()
                        && (sc.message_mask & bit != 0)
                        && sc.created
                        && sc.started
                        && sc.enabled_called
                        && sc.managed_handle != 0
                        && s.active_in_hierarchy(e.owner)
                    {
                        handles.push(sc.managed_handle);
                    }
                }
            }
            if !handles.is_empty() {
                if let Some(f) = api.invoke_batch {
                    // SAFETY: `handles` is a valid slice of live managed script handles for the duration of the call.
                    unsafe { f(handles.as_ptr(), handles.len() as i32, msg as i32) };
                } else {
                    for &h in &handles {
                        invoke(&api, h, msg);
                    }
                }
            }
            handles.clear();
            self.batch_handles.set(handles);
        }
        // Remember the flags of the edit instances (for a teardown without the scene).
        let s = scene.borrow();
        let mut st = self.st.borrow_mut();
        for &id in &ids {
            if let Some(sc) = s.get_as::<ScriptComponent>(id)
                && let Some(e) = st.edit_instances.get_mut(&id)
                && e.handle == sc.managed_handle
            {
                e.awoken = sc.awoken;
                e.enabled_called = sc.enabled_called;
            }
        }
    }

    /// OnDisable/OnDestroy for every edit-mode instance.
    pub fn stop_edit_mode(&self, scene: &RefCell<Scene>) {
        self.reset_stale(scene);
        let instances: Vec<(ObjectId, EditInstance)> =
            std::mem::take(&mut self.st.borrow_mut().edit_instances).into_iter().collect();
        let api = self.managed_api();
        for (id, inst) in instances {
            if snap(scene, id).is_some_and(|s| s.handle == inst.handle) {
                self.destroy_instance(scene, id);
            } else if let Some(api) = &api {
                invoke(api, inst.handle, ScriptMessage::OnDisable);
                invoke(api, inst.handle, ScriptMessage::OnDestroy);
                destroy_script(api, inst.handle);
            }
        }
        // Components that failed to create in edit mode get another chance (e.g. after a recompile).
        let ids: Vec<ObjectId> = scene.borrow().view::<ScriptComponent>().to_vec();
        let mut s = scene.borrow_mut();
        for id in ids {
            if let Some(sc) = s.get_as_mut::<ScriptComponent>(id)
                && sc.managed_handle == 0
            {
                sc.failed = false;
            }
        }
    }

    /// Edit instances torn down without the scene (code reload): their components are reset by `reset_stale`.
    fn drop_edit_instances(&self) {
        let instances = std::mem::take(&mut self.st.borrow_mut().edit_instances);
        if instances.is_empty() {
            return;
        }
        let api = self.managed_api();
        for inst in instances.values() {
            if let Some(api) = &api {
                if inst.enabled_called {
                    invoke(api, inst.handle, ScriptMessage::OnDisable);
                }
                if inst.awoken {
                    invoke(api, inst.handle, ScriptMessage::OnDestroy);
                }
                destroy_script(api, inst.handle);
            }
            self.st.borrow_mut().stale_handles.insert(inst.handle);
        }
    }

    fn reset_stale(&self, scene: &RefCell<Scene>) {
        let stale = std::mem::take(&mut self.st.borrow_mut().stale_handles);
        if stale.is_empty() {
            return;
        }
        let ids: Vec<ObjectId> = scene.borrow().view::<ScriptComponent>().to_vec();
        let mut s = scene.borrow_mut();
        for id in ids {
            if let Some(sc) = s.get_as_mut::<ScriptComponent>(id)
                && sc.managed_handle != 0
                && stale.contains(&sc.managed_handle)
            {
                sc.managed_handle = 0;
                reset_flags(sc);
                sc.failed = false;
            }
        }
    }

    // ------------------------------------------------------------------ ordering

    /// Script components in execution order (Script Execution Order / [DefaultExecutionOrder]), then scene order.
    /// Cached until the scene's script family or the execution order changes; returns a snapshot (scripts may change
    /// the scene while it is walked).
    fn ordered_scripts(&self, scene: &RefCell<Scene>) -> Rc<[ObjectId]> {
        let s = scene.borrow();
        let key = (s.uid(), s.family_version("Script"), self.st.borrow().order_generation);
        if self.st.borrow().ordered_key == Some(key) {
            return self.st.borrow().ordered.clone();
        }
        let ids: Vec<ObjectId> = s.view::<ScriptComponent>().to_vec();
        let mut ordered: Vec<(i32, ObjectId)> = ids
            .into_iter()
            .filter(|&id| id != 0)
            .filter_map(|id| s.get_as::<ScriptComponent>(id).map(|sc| (self.execution_order(&sc.script_type), id)))
            .collect();
        ordered.sort_by_key(|(order, _)| *order); // stable
        let list: Rc<[ObjectId]> = ordered.into_iter().map(|(_, id)| id).collect();
        let mut st = self.st.borrow_mut();
        st.ordered = list.clone();
        st.ordered_key = Some(key);
        list
    }

    // ------------------------------------------------------------------ instances

    fn type_mask_for(&self, api: &ManagedApi, ty: &str, handle: isize) -> i32 {
        if let Some(m) = self.st.borrow().type_masks.get(ty).copied() {
            return m;
        }
        // SAFETY: managed entry point; valid handle.
        let m = api.message_mask.map_or(!0, |f| unsafe { f(handle) });
        self.st.borrow_mut().type_masks.insert(ty.to_owned(), m);
        m
    }

    fn create_instance(&self, scene: &RefCell<Scene>, id: ObjectId) {
        let Some(api) = self.managed_api() else { return };
        let (owner, ty, fields) = {
            let s = scene.borrow();
            let Some(e) = s.component(id) else { return };
            let Some(sc) = e.data.downcast_ref::<ScriptComponent>() else { return };
            if sc.created || sc.failed {
                return;
            }
            let has_fields = sc.fields.as_object().is_some_and(|m| !m.is_empty());
            let fields = has_fields.then(|| sc.fields.to_string());
            (e.owner, sc.script_type.clone(), fields)
        };
        if ty.is_empty() {
            with_sc(scene, id, |sc| sc.failed = true);
            return;
        }
        let t = cstring(&ty);
        // SAFETY: managed entry point with a NUL-terminated type name.
        let h = api.create_script.map_or(0, |f| unsafe { f(owner, id, t.as_ptr()) });
        if h == 0 {
            with_sc(scene, id, |sc| sc.failed = true);
            if self.st.borrow_mut().warned_missing.insert(ty.clone()) {
                log_warn!("Script class '{ty}' could not be created (missing or not a MonoBehaviour)");
            }
            return;
        }
        let mask = self.type_mask_for(&api, &ty, h);
        with_sc(scene, id, |sc| {
            sc.managed_handle = h;
            sc.created = true;
            sc.message_mask = mask;
        });
        if let Some(fields) = fields
            && let Some(f) = api.apply_fields
        {
            let fields = cstring(&fields);
            // SAFETY: managed entry point; NUL-terminated JSON.
            unsafe { f(h, fields.as_ptr()) };
        }
    }

    fn destroy_instance(&self, scene: &RefCell<Scene>, id: ObjectId) {
        let Some(s) = snap(scene, id) else { return };
        if s.handle == 0 {
            with_sc(scene, id, reset_flags);
            return;
        }
        if let Some(api) = self.managed_api() {
            if s.enabled_called {
                invoke(&api, s.handle, ScriptMessage::OnDisable);
            }
            if s.awoken {
                invoke(&api, s.handle, ScriptMessage::OnDestroy);
            }
            destroy_script(&api, s.handle);
        }
        with_sc(scene, id, |sc| {
            if sc.managed_handle == s.handle {
                sc.managed_handle = 0;
                reset_flags(sc);
                sc.failed = false;
            }
        });
    }

    /// Awake (once, when the object is active, even if the script is disabled), then the OnEnable/OnDisable
    /// transition for the component's current state. Instances on inactive objects wait here until activation.
    fn awake_and_enable(&self, scene: &RefCell<Scene>, api: &ManagedApi, id: ObjectId) {
        let Some(mut s) = snap(scene, id).filter(|s| s.created) else { return };
        if !s.awoken && s.object_active {
            with_sc(scene, id, |sc| sc.awoken = true);
            invoke(api, s.handle, ScriptMessage::Awake);
            let Some(refreshed) = snap(scene, id).filter(|s| s.created) else { return };
            s = refreshed;
        }
        if s.active && s.awoken && !s.enabled_called {
            with_sc(scene, id, |sc| sc.enabled_called = true);
            invoke(api, s.handle, ScriptMessage::OnEnable);
        } else if !s.active && s.enabled_called {
            with_sc(scene, id, |sc| sc.enabled_called = false);
            invoke(api, s.handle, ScriptMessage::OnDisable);
        }
    }

    // ------------------------------------------------------------------ play mode

    pub fn begin_play(&self, scene: &RefCell<Scene>) {
        {
            let mut st = self.st.borrow_mut();
            st.playing = true;
        }
        self.shared.pending.borrow_mut().clear();
        self.shared.removed.borrow_mut().clear();
        self.reset_stale(scene);
        let listener = Box::new(Listener { shared: self.shared.clone() });
        let previous = scene.borrow_mut().set_listener(Some(listener));
        self.st.borrow_mut().previous_listener = previous;
        for &id in self.ordered_scripts(scene).iter() {
            with_sc(scene, id, |sc| {
                reset_flags(sc);
                sc.failed = false;
                sc.managed_handle = 0;
            });
        }
        // [RuntimeInitializeOnLoadMethod]: everything but AfterSceneLoad runs before the scene's objects wake up,
        // batched into one FFI call.
        let _ = self.call(&json!({"cmd": "runtimeInitBatch", "loadTypes": [4, 2, 3, 1]}));
        self.st.borrow_mut().after_scene_load_pending = true;
        self.prepare(scene);
    }

    pub fn end_play(&self, scene: &RefCell<Scene>) {
        self.process_removed();
        for &id in self.ordered_scripts(scene).iter() {
            self.destroy_instance(scene, id);
        }
        self.process_removed();
        self.st.borrow_mut().playing = false;
        // A replacement scene can reuse serialized object IDs. Include timers scheduled by OnDestroy.
        self.call(&json!({"cmd": "clearScheduledDestroy"}));
        self.shared.pending.borrow_mut().clear();
        let previous = self.st.borrow_mut().previous_listener.take();
        scene.borrow_mut().set_listener(previous);
    }

    /// Awake / OnEnable / Start for scripts that need them.
    pub fn prepare(&self, scene: &RefCell<Scene>) {
        self.process_removed();
        if !self.playing() {
            return;
        }
        let Some(api) = self.managed_api() else { return };
        let after_scene_load = self.st.borrow().after_scene_load_pending;
        let list = self.ordered_scripts(scene);
        // Single-pass collection of only scripts needing Create / Awake / OnEnable / OnDisable / Start.
        let mut to_create: Vec<ObjectId> = Vec::new();
        let mut to_awake_enable: Vec<ObjectId> = Vec::new();
        let mut to_start: Vec<ObjectId> = Vec::new();
        {
            let s = scene.borrow();
            for &id in list.iter() {
                let Some(e) = s.component(id) else { continue };
                let Some(sc) = e.data.downcast_ref::<ScriptComponent>() else { continue };
                if !sc.created {
                    if !sc.failed {
                        to_create.push(id);
                        to_awake_enable.push(id);
                        to_start.push(id);
                    }
                    continue;
                }
                let obj_active = s.active_in_hierarchy(e.owner);
                let active = e.enabled && obj_active;
                if (!sc.awoken && obj_active)
                    || (active && sc.awoken && !sc.enabled_called)
                    || (!active && sc.enabled_called)
                {
                    to_awake_enable.push(id);
                }
                if !sc.started && active {
                    to_start.push(id);
                }
            }
        }
        if !after_scene_load && to_create.is_empty() && to_awake_enable.is_empty() && to_start.is_empty() {
            return;
        }
        // Pass 0: create managed instances, so that Awake can resolve sibling scripts.
        for &id in &to_create {
            self.create_instance(scene, id);
        }
        // Pass 1: Awake, then OnEnable/OnDisable transitions.
        for &id in &to_awake_enable {
            self.awake_and_enable(scene, &api, id);
        }
        let ran_after_scene_load = std::mem::take(&mut self.st.borrow_mut().after_scene_load_pending);
        if ran_after_scene_load {
            // AfterSceneLoad: after Awake/OnEnable of the first scene, before Start.
            self.run_runtime_init(0);
        }
        // Pass 2: Start. If Awake/OnEnable/AfterSceneLoad changed the script list, scan freshly so newly spawned
        // active scripts start in execution order; otherwise walk only `to_start`.
        let list_changed = ran_after_scene_load || {
            let s = scene.borrow();
            let cur_key = (s.uid(), s.family_version("Script"), self.st.borrow().order_generation);
            self.st.borrow().ordered_key != Some(cur_key) || !self.shared.pending.borrow().is_empty()
        };
        if list_changed {
            self.flush_pending(scene);
            let fresh = self.ordered_scripts(scene);
            for &id in fresh.iter() {
                if let Some(s) = snap(scene, id)
                    && s.created
                    && !s.started
                    && s.active
                {
                    with_sc(scene, id, |sc| sc.started = true);
                    invoke(&api, s.handle, ScriptMessage::Start);
                }
            }
        } else {
            for &id in &to_start {
                if let Some(s) = snap(scene, id)
                    && s.created
                    && !s.started
                    && s.active
                {
                    with_sc(scene, id, |sc| sc.started = true);
                    invoke(&api, s.handle, ScriptMessage::Start);
                }
            }
        }
    }

    /// Instantiates scripts added during the current frame (Awake + OnEnable now when their object is active, Start
    /// with the next prepare).
    pub fn flush_pending(&self, scene: &RefCell<Scene>) {
        self.process_removed();
        if !self.playing() {
            return;
        }
        let ids = std::mem::take(&mut *self.shared.pending.borrow_mut());
        if ids.is_empty() {
            return;
        }
        let Some(api) = self.managed_api() else { return };
        for &id in &ids {
            if snap(scene, id).is_some_and(|s| !s.created) {
                self.create_instance(scene, id);
            }
        }
        for &id in &ids {
            self.awake_and_enable(scene, &api, id);
        }
    }

    /// Runs the activation messages of `components` now (SetActive, `enabled`): Awake / OnEnable for the ones that
    /// became active, OnDisable for the ones that stopped being active. Start waits for the next prepare. The
    /// components run in execution order.
    pub fn sync_components(&self, scene: &RefCell<Scene>, components: &[ObjectId]) {
        self.process_removed();
        if !self.playing() || components.is_empty() {
            return;
        }
        let Some(api) = self.managed_api() else { return };
        let wanted: FastSet<ObjectId> = components.iter().copied().collect();
        let list: Vec<ObjectId> =
            self.ordered_scripts(scene).iter().copied().filter(|id| wanted.contains(id)).collect();
        for &id in &list {
            if snap(scene, id).is_some_and(|s| !s.created) {
                self.create_instance(scene, id);
            }
        }
        for &id in &list {
            self.awake_and_enable(scene, &api, id);
        }
    }

    fn send_all(&self, scene: &RefCell<Scene>, msg: ScriptMessage) {
        self.process_removed();
        if !self.playing() {
            return;
        }
        let Some(api) = self.managed_api() else { return };
        let bit = 1i32 << msg as i32;
        let ordered = self.ordered_scripts(scene);
        if ordered.is_empty() {
            return;
        }
        let mut handles = self.batch_handles.take();
        handles.clear();
        {
            let s = scene.borrow();
            for &id in ordered.iter() {
                if let Some(e) = s.component(id)
                    && e.enabled
                    && let Some(sc) = e.data.downcast_ref::<ScriptComponent>()
                    && (sc.message_mask & bit != 0)
                    && sc.created
                    && sc.started
                    && sc.enabled_called
                    && sc.managed_handle != 0
                    && s.active_in_hierarchy(e.owner)
                {
                    handles.push(sc.managed_handle);
                }
            }
        }
        if !handles.is_empty() {
            if let Some(f) = api.invoke_batch {
                // SAFETY: `handles` holds `len` live script handles valid for this call.
                unsafe { f(handles.as_ptr(), handles.len() as i32, msg as i32) };
            } else {
                for &h in &handles {
                    invoke(&api, h, msg);
                }
            }
        }
        handles.clear();
        self.batch_handles.set(handles);
    }

    pub fn update(&self, scene: &RefCell<Scene>) {
        self.send_all(scene, ScriptMessage::Update);
    }
    pub fn late_update(&self, scene: &RefCell<Scene>) {
        self.send_all(scene, ScriptMessage::LateUpdate);
    }
    pub fn fixed_update(&self, scene: &RefCell<Scene>) {
        self.send_all(scene, ScriptMessage::FixedUpdate);
    }

    /// OnDisable/OnDestroy for live instances whose components were removed from the scene since the last call
    /// (queued by the scene listener while playing).
    pub fn process_removed(&self) {
        let removed = std::mem::take(&mut *self.shared.removed.borrow_mut());
        if removed.is_empty() {
            return;
        }
        let Some(api) = self.managed_api() else { return };
        for r in removed {
            if r.enabled_called {
                invoke(&api, r.handle, ScriptMessage::OnDisable);
            }
            if r.awoken {
                invoke(&api, r.handle, ScriptMessage::OnDestroy);
            }
            destroy_script(&api, r.handle);
        }
    }

    /// OnDisable/OnDestroy for the scripts on `objects` and their descendants while they still exist (call before
    /// `Scene::flush_destroyed` / `destroy_immediate` so OnDestroy can read the object).
    pub fn destroy_object_scripts(&self, scene: &RefCell<Scene>, objects: &[ObjectId]) {
        let mut stack: Vec<ObjectId> = objects.to_vec();
        let mut comps = Vec::new();
        {
            let s = scene.borrow();
            while let Some(go) = stack.pop() {
                let Some(g) = s.get(go) else { continue };
                comps.extend(g.components().iter().copied().filter(|&c| s.get_as::<ScriptComponent>(c).is_some()));
                stack.extend(g.children().iter().copied());
            }
        }
        for c in comps {
            self.destroy_instance(scene, c);
        }
    }

    /// Collision/trigger messages for the scripts on both objects of every event.
    pub fn dispatch_physics_events(&self, scene: &RefCell<Scene>, events: &[CollisionEvent]) {
        self.process_removed();
        if !self.playing() {
            return;
        }
        let Some(f) = self.managed_api().and_then(|a| a.invoke_collision) else { return };
        let mut handles: Vec<isize> = Vec::new();
        for e in events {
            let msg = match (e.kind, e.is_2d) {
                (PhysicsMessage::CollisionEnter, false) => 0,
                (PhysicsMessage::CollisionExit, false) => 1,
                (PhysicsMessage::TriggerEnter, false) => 2,
                (PhysicsMessage::TriggerExit, false) => 3,
                (PhysicsMessage::CollisionEnter, true) => 4,
                (PhysicsMessage::CollisionExit, true) => 5,
                (PhysicsMessage::TriggerEnter, true) => 6,
                (PhysicsMessage::TriggerExit, true) => 7,
                (PhysicsMessage::CollisionStay, false) => 8,
                (PhysicsMessage::TriggerStay, false) => 9,
                (PhysicsMessage::CollisionStay, true) => 10,
                (PhysicsMessage::TriggerStay, true) => 11,
            };
            let phys_bit = 1i32 << (8 + msg);
            for side in 0..2 {
                let (me, other, other_col) =
                    if side == 0 { (e.a, e.b, e.collider_b) } else { (e.b, e.a, e.collider_a) };
                handles.clear();
                {
                    let s = scene.borrow();
                    let Some(go) = s.get(me) else { continue };
                    for &c in go.components() {
                        if let Some(entry) = s.component(c)
                            && entry.enabled
                            && let Some(sc) = entry.data.downcast_ref::<ScriptComponent>()
                            && sc.created
                            && sc.awoken
                            && sc.managed_handle != 0
                            && (sc.message_mask & phys_bit != 0)
                        {
                            handles.push(sc.managed_handle);
                        }
                    }
                }
                if handles.is_empty() {
                    continue;
                }
                let sign = if side == 0 { 1.0 } else { -1.0 };
                let data = [
                    e.normal.x * sign,
                    e.normal.y * sign,
                    e.normal.z * sign,
                    e.point.x,
                    e.point.y,
                    e.point.z,
                    e.relative_velocity.x * sign,
                    e.relative_velocity.y * sign,
                    e.relative_velocity.z * sign,
                    f32::from_bits(other_col),
                ];
                for &h in &handles {
                    // SAFETY: managed entry point; `data` holds 10 floats (`data[9]` = other collider id bits).
                    unsafe { f(h, msg, other, data.as_ptr()) };
                }
            }
        }
    }

    /// UI events for script listeners.
    pub fn dispatch_ui_events(&self, events: &[UiEvent]) {
        if !self.playing() {
            return;
        }
        let Some(f) = self.managed_api().and_then(|a| a.invoke_event) else { return };
        for e in events {
            // SAFETY: managed entry point.
            unsafe { f(e.component, e.kind, e.value) };
        }
    }

    /// Pushes per-frame `Time` and `Screen` values into managed static caches (`active == 0` restores direct FFI).
    pub fn sync_frame_state(&self, floats: &[f32; 8], ints: &[i32; 4]) {
        if !self.ready() {
            return;
        }
        let Some(f) = self.managed_api().and_then(|a| a.sync_frame_state) else { return };
        // SAFETY: managed entry point; `floats` has 8 elements and `ints` has 4 elements.
        unsafe { f(floats.as_ptr(), ints.as_ptr()) };
    }

    /// Dispatches a UI Toolkit event via the binary `ManagedApi::uitk_event` hook when available.
    /// Returns `Some(flags)` (bit 0 = stop propagation, bit 1 = prevent default) or `None` if unavailable.
    pub fn dispatch_uitk_event(
        &self,
        data: &crate::interop::UitkEventData,
        prev_json: Option<&str>,
        new_json: Option<&str>,
    ) -> Option<i32> {
        if !self.ready() {
            return Some(0);
        }
        let f = self.managed_api()?.uitk_event?;
        let prev_c = prev_json.map(cstring);
        let new_c = new_json.map(cstring);
        let prev_ptr = prev_c.as_ref().map_or(std::ptr::null(), |s| s.as_ptr());
        let new_ptr = new_c.as_ref().map_or(std::ptr::null(), |s| s.as_ptr());
        // SAFETY: managed entry point; `data` and optional NUL-terminated JSON strings live for the call.
        Some(unsafe { f(data, prev_ptr, new_ptr) })
    }

    /// Invokes a UI Toolkit `ListView` callback via `ManagedApi::uitk_list_op` without JSON when available.
    pub fn uitk_list_op(&self, op: i32, handle: u32, item: u32, index: i32, sel: &[i32]) -> Option<u32> {
        if !self.ready() {
            return Some(0);
        }
        let f = self.managed_api()?.uitk_list_op?;
        let sel_ptr = if sel.is_empty() { std::ptr::null() } else { sel.as_ptr() };
        // SAFETY: managed entry point; `sel` holds `sel.len()` elements.
        Some(unsafe { f(op, handle, item, index, sel_ptr, sel.len() as i32) })
    }

    /// Current field values of a live instance (`ScriptComponent::managed_handle`), for the play-mode inspector.
    pub fn live_fields(&self, handle: isize) -> Json {
        let empty = || Json::Object(Default::default());
        if handle == 0 {
            return empty();
        }
        let Some(f) = self.managed_api().and_then(|a| a.get_fields) else { return empty() };
        // SAFETY: managed entry point; the buffer holds `cap` bytes.
        let json = fill_string(|b, c| unsafe { f(handle, b, c) });
        match parse(&json) {
            j @ Json::Object(_) => j,
            _ => empty(),
        }
    }

    /// Writes one field into a live instance (inspector edits while playing). No-op without an instance.
    pub fn apply_live_field(&self, handle: isize, name: &str, value: &Json) {
        if handle == 0 {
            return;
        }
        let Some(f) = self.managed_api().and_then(|a| a.apply_fields) else { return };
        let mut patch = serde_json::Map::new();
        patch.insert(name.to_owned(), value.clone());
        let text = cstring(&Json::Object(patch).to_string());
        // SAFETY: managed entry point; NUL-terminated JSON.
        unsafe { f(handle, text.as_ptr()) };
    }
}
