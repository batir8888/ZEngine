//! Every method of the control server with its parameters: `rpc.discover` (OpenRPC-style), parameter checks, and
//! the cross-check with the `zengine` command manifest.

use serde_json::{Map, json};
use zengine_core::Json;

use crate::error::{CliError, CliResult, Kind};

/// What a method works on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Answered by the server itself (`rpc.discover`).
    Server,
    /// The running editor or player (status, play mode, undo...): live only.
    Editor,
    /// A scene: the editor's open scene live, else a scene file (`scene` parameter).
    Scene,
    /// The asset database and asset files.
    Assets,
    /// ProjectSettings.json and project facts.
    Settings,
    /// The project's C# code: compile, run snippets and `[CliCommand]` methods. In the running editor, or in a hidden
    /// editor the CLI starts for the call (`zengine-editor --rpc`).
    Scripts,
    /// A running game (`zengine-player --remote`): its status, log, screenshots, pause and quit. The game also
    /// answers the methods on its running scene (`scene.tree`, `object.*`, `component.*`, `prefab.instantiate`).
    Player,
}

/// Scene methods a running game answers (on its playing scene; nothing is saved).
pub const PLAYER_SCENE_METHODS: &[&str] = &[
    "scene.tree",
    "object.get",
    "object.find",
    "object.create",
    "object.delete",
    "object.rename",
    "object.reparent",
    "object.duplicate",
    "object.update",
    "component.add",
    "component.remove",
    "component.set",
    "prefab.instantiate",
];

/// Profiling and diagnostic methods a running game answers (`zengine profile ... --game`).
pub const PLAYER_PROFILE_METHODS: &[&str] =
    &["profile.capture", "profile.trace", "profile.recording", "memory.live", "render.rdoc_capture"];

pub struct Param {
    pub name: &'static str,
    /// JSON type: string, boolean, integer, object, array, any.
    pub ty: &'static str,
    pub required: bool,
    pub help: &'static str,
}

pub struct Method {
    pub name: &'static str,
    pub summary: &'static str,
    pub scope: Scope,
    /// Changes the scene, assets or settings (scene edits are one undo step each in the editor).
    pub mutates: bool,
    pub params: &'static [Param],
}

const fn req(name: &'static str, ty: &'static str, help: &'static str) -> Param {
    Param { name, ty, required: true, help }
}
const fn opt(name: &'static str, ty: &'static str, help: &'static str) -> Param {
    Param { name, ty, required: false, help }
}

const SCENE: Param =
    opt("scene", "string", "Scene (Assets/... path or GUID); default: the open scene (live), else the start scene");
const DRY: Param = opt("dryRun", "boolean", "Only report what would change");
const PLAY: Param =
    opt("playMode", "boolean", "Allow the change while the editor is in Play Mode (it is lost when play stops)");
const OBJECT: Param = req("object", "any", "Object id, or hierarchy path (Root/Child, Name#2)");
const FORCE: Param = opt("force", "boolean", "Values the engine reads differently are a warning, not an error");

use Scope::*;

macro_rules! m {
    ($name:literal, $scope:ident, $mutates:literal, $summary:literal, [$($p:expr),* $(,)?]) => {
        Method { name: $name, summary: $summary, scope: $scope, mutates: $mutates, params: &[$($p),*] }
    };
}

pub const METHODS: &[Method] = &[
    m!("rpc.discover", Server, false, "This list of methods with their parameters", []),
    // ------------------------------------------------------------------ editor
    m!("editor.status", Editor, false, "Compile state, play mode, open scene, unsaved changes, blocking dialog", []),
    m!(
        "editor.quit",
        Editor,
        false,
        "Close the editor (refuses with unsaved changes unless save or force)",
        [opt("save", "boolean", "Save the open scene first"), opt("force", "boolean", "Discard unsaved changes"),]
    ),
    m!(
        "editor.logs",
        Editor,
        false,
        "Entries of the editor log",
        [
            opt("level", "string", "Lowest level: info, warning, error"),
            opt("since", "integer", "Only entries after this seq"),
            opt("limit", "integer", "At most the newest N entries (default 1000)"),
        ]
    ),
    m!(
        "editor.screenshot",
        Editor,
        false,
        "PNG of the editor window after the next frame",
        [
            req("path", "string", "Output file (absolute path)"),
            opt("view", "string", "Bring this window to the front first: scene or game"),
        ]
    ),
    m!(
        "editor.command",
        Editor,
        false,
        "Run an editor automation command (menu:..., window:..., play, save...)",
        [req("command", "string", "The command"),]
    ),
    m!("editor.undo", Editor, true, "Undo the last scene change", []),
    m!("editor.redo", Editor, true, "Redo the last undone scene change", []),
    m!(
        "editor.save",
        Editor,
        true,
        "Save the open scene (or the prefab being edited)",
        [opt("all", "boolean", "Also the project settings"),]
    ),
    m!(
        "editor.select",
        Editor,
        false,
        "Select objects in the hierarchy (none: clear the selection)",
        [opt("objects", "array", "Object ids or hierarchy paths"),]
    ),
    // ------------------------------------------------------------------ play mode
    m!("play.start", Editor, false, "Enter Play Mode", []),
    m!("play.stop", Editor, false, "Leave Play Mode", []),
    m!("play.pause", Editor, false, "Pause or resume Play Mode", [opt("paused", "boolean", "Pause (default: toggle)")]),
    m!(
        "play.step",
        Editor,
        false,
        "Pause and advance Play Mode by frames",
        [opt("frames", "integer", "Frames (default 1)")]
    ),
    m!("play.status", Editor, false, "Whether the editor plays, is paused, and since when", []),
    m!(
        "multiplayer.start",
        Editor,
        false,
        "Start a Multiplayer Play Mode group",
        [
            opt("players", "integer", "Number of clients (1-8, default 2)"),
            opt("headless", "boolean", "Run clients without windows"),
            opt("peerHosted", "boolean", "Use a player as host"),
            opt("port", "integer", "Game port (0 selects a free port)")
        ]
    ),
    m!("multiplayer.status", Editor, false, "List Multiplayer Play Mode instances", []),
    m!(
        "multiplayer.stop",
        Editor,
        false,
        "Stop one virtual player or the whole group",
        [opt("player", "integer", "Virtual player number (1-based)")]
    ),
    m!(
        "profile.capture",
        Editor,
        false,
        "Profiler samples of the last frames as CSV",
        [opt("frames", "integer", "Wait this many frames first (default 0)"),]
    ),
    m!("profile.trace", Editor, false, "Chrome Trace / Perfetto JSON of recent CPU and GPU spans", []),
    m!("profile.recording", Editor, false, "Snapshot current profiler history as .zprof.json", []),
    m!("memory.live", Editor, false, "Live process, GPU and native memory tag statistics", []),
    m!("render.rdoc_capture", Editor, false, "Trigger a RenderDoc frame capture when RenderDoc is attached", []),
    // ------------------------------------------------------------------ a running game
    m!("player.status", Player, false, "The running game: scene, frame, time, paused, window size", []),
    m!(
        "player.logs",
        Player,
        false,
        "Entries of the game's log",
        [
            opt("level", "string", "Lowest level: info, warning, error"),
            opt("since", "integer", "Only entries after this seq"),
            opt("limit", "integer", "At most the newest N entries (default 1000)"),
        ]
    ),
    m!(
        "player.screenshot",
        Player,
        false,
        "PNG of the next frame the game draws",
        [req("path", "string", "Output file (absolute path)")]
    ),
    m!("player.quit", Player, false, "Quit the game (as Application.Quit)", []),
    m!(
        "player.pause",
        Player,
        false,
        "Pause or resume the game",
        [opt("paused", "boolean", "Pause (default: toggle)")]
    ),
    m!(
        "player.step",
        Player,
        false,
        "Pause and advance the game by frames",
        [opt("frames", "integer", "Frames (default 1)")]
    ),
    m!(
        "player.input",
        Player,
        false,
        "Inject keyboard, mouse, wheel, or text input into the running game",
        [
            opt("key", "string", "Key name (e.g. Escape, W, Space, Tab, F1) or virtual-key code"),
            opt("down", "boolean", "Key/button pressed (true) or released (false); omit with key for single-frame tap"),
            opt("mouseX", "number", "Mouse cursor X in client pixels"),
            opt("mouseY", "number", "Mouse cursor Y in client pixels"),
            opt("mouseDeltaX", "number", "Raw relative mouse delta X (for locked cursor look)"),
            opt("mouseDeltaY", "number", "Raw relative mouse delta Y (for locked cursor look)"),
            opt("mouseButton", "integer", "Mouse button index (0 left, 1 right, 2 middle)"),
            opt("wheel", "number", "Mouse wheel scroll notches"),
            opt("text", "string", "Unicode text characters to type"),
            opt("reset", "boolean", "Clear all held keys and buttons"),
        ]
    ),
    // ------------------------------------------------------------------ scenes
    m!("scene.list", Assets, false, "Every .scene with its GUID and whether it is in the build", []),
    m!(
        "scene.new",
        Assets,
        true,
        "Create a scene file",
        [
            req("path", "string", "Assets/....scene"),
            opt("template", "string", "default (camera and light) or empty"),
            DRY,
        ]
    ),
    m!(
        "scene.open",
        Editor,
        false,
        "Open a scene in the editor",
        [
            req("path", "string", "Scene (Assets/... path or GUID)"),
            opt("save", "boolean", "Save the open scene first"),
            opt("force", "boolean", "Discard the open scene's unsaved changes"),
        ]
    ),
    m!(
        "scene.save",
        Editor,
        true,
        "Save the open scene, or save it as a new file",
        [opt("path", "string", "Save as this Assets/....scene"),]
    ),
    m!(
        "scene.tree",
        Scene,
        false,
        "The object hierarchy",
        [
            SCENE,
            opt("depth", "integer", "Levels below the roots (0: roots only)"),
            opt("components", "boolean", "Every component with its properties"),
        ]
    ),
    m!(
        "scene.validate",
        Assets,
        false,
        "Check ids, parents, references, component types; all scenes when none is named",
        [SCENE]
    ),
    m!(
        "object.get",
        Scene,
        false,
        "An object with all its components and properties",
        [OBJECT, opt("component", "string", "Only this component (type, C# class, Type#2)"), SCENE,]
    ),
    m!(
        "object.find",
        Scene,
        false,
        "Objects by name pattern, tag and component type",
        [
            opt("name", "string", "Name pattern (* and ?)"),
            opt("tag", "string", "Tag"),
            opt("component", "string", "Component type or C# class"),
            SCENE,
        ]
    ),
    m!(
        "object.create",
        Scene,
        true,
        "Create an object",
        [
            req("name", "string", "Name"),
            opt("parent", "string", "Parent object"),
            opt("pos", "any", "Local position \"x,y,z\" or [x,y,z]"),
            opt("rot", "any", "Local Euler angles in degrees"),
            opt("scale", "any", "Local scale"),
            opt("primitive", "string", "cube, sphere, capsule, cylinder, plane, quad"),
            opt("components", "array", "Component types to add"),
            opt("tag", "string", "Tag"),
            SCENE,
            DRY,
            PLAY,
        ]
    ),
    m!("object.delete", Scene, true, "Delete an object and its children", [OBJECT, SCENE, DRY, PLAY]),
    m!("object.rename", Scene, true, "Rename an object", [OBJECT, req("name", "string", "New name"), SCENE, DRY, PLAY]),
    m!(
        "object.reparent",
        Scene,
        true,
        "Move an object under another parent (\"/\" for the root)",
        [
            OBJECT,
            req("parent", "string", "New parent, or \"/\""),
            opt("keepWorld", "boolean", "Keep the world transform"),
            opt("index", "integer", "Position among the siblings"),
            SCENE,
            DRY,
            PLAY,
        ]
    ),
    m!("object.duplicate", Scene, true, "Copy an object and its children", [OBJECT, SCENE, DRY, PLAY]),
    m!(
        "object.update",
        Scene,
        true,
        "Set an object's active state and/or tag",
        [OBJECT, opt("active", "boolean", "Active"), opt("tag", "string", "Tag"), SCENE, DRY, PLAY,]
    ),
    m!(
        "component.add",
        Scene,
        true,
        "Add a component (a built-in type or a C# class)",
        [
            OBJECT,
            req("type", "string", "Component type or C# class"),
            opt("props", "object", "Properties to set"),
            FORCE,
            SCENE,
            DRY,
            PLAY,
        ]
    ),
    m!(
        "component.remove",
        Scene,
        true,
        "Remove a component",
        [OBJECT, req("type", "string", "Component type (Type#2 for the second)"), SCENE, DRY, PLAY,]
    ),
    m!(
        "component.set",
        Scene,
        true,
        "Set component properties",
        [
            OBJECT,
            req("type", "string", "Component type, C# class or Transform"),
            req("props", "object", "Property values (JSON)"),
            FORCE,
            SCENE,
            DRY,
            PLAY,
        ]
    ),
    // ------------------------------------------------------------------ prefabs
    m!(
        "prefab.create",
        Scene,
        true,
        "Save an object as a prefab asset; it becomes an instance",
        [OBJECT, req("out", "string", "Assets/....prefab"), SCENE, DRY, PLAY,]
    ),
    m!(
        "prefab.variant",
        Assets,
        true,
        "Create a variant of a prefab",
        [req("base", "string", "Base prefab"), req("out", "string", "Assets/....prefab"), DRY,]
    ),
    m!(
        "prefab.instantiate",
        Scene,
        true,
        "Place a prefab (or model) instance",
        [
            req("prefab", "string", "Prefab or model asset"),
            opt("parent", "string", "Parent object"),
            opt("pos", "any", "Local position"),
            opt("name", "string", "Name of the instance"),
            SCENE,
            DRY,
            PLAY,
        ]
    ),
    m!("prefab.apply", Scene, true, "Write an instance's changes to its prefab", [OBJECT, SCENE, DRY, PLAY]),
    m!("prefab.revert", Scene, true, "Drop an instance's overrides", [OBJECT, SCENE, DRY, PLAY]),
    m!("prefab.unpack", Scene, true, "Turn an instance into plain objects", [OBJECT, SCENE, DRY, PLAY]),
    // ------------------------------------------------------------------ assets
    m!(
        "asset.list",
        Assets,
        false,
        "Assets with path, GUID and type",
        [opt("type", "string", "Asset type"), opt("path", "string", "Path pattern"),]
    ),
    m!(
        "asset.info",
        Assets,
        false,
        "An asset's .meta, import settings and sub-assets",
        [req("asset", "string", "Path or GUID")]
    ),
    m!("asset.refresh", Assets, true, "Scan the project; create missing .meta files", [DRY]),
    m!(
        "asset.create",
        Assets,
        true,
        "Create an asset (file and .meta)",
        [
            req(
                "kind",
                "string",
                "folder, material, scene, prefab, script, shader, shadergraph, compute, controller, animation, text, scriptable-object"
            ),
            req("path", "string", "Path of the new asset"),
            opt("props", "object", "Material properties or ScriptableObject field values"),
            opt("class", "string", "ScriptableObject class"),
            DRY,
        ]
    ),
    m!(
        "asset.move",
        Assets,
        true,
        "Move an asset with its .meta",
        [req("src", "string", "Asset"), req("dst", "string", "New path or folder"), DRY]
    ),
    m!(
        "asset.rename",
        Assets,
        true,
        "Rename an asset",
        [req("asset", "string", "Asset"), req("name", "string", "New name"), DRY]
    ),
    m!(
        "asset.duplicate",
        Assets,
        true,
        "Copy an asset with a new GUID",
        [req("asset", "string", "Asset"), opt("dst", "string", "Destination"), DRY]
    ),
    m!(
        "asset.delete",
        Assets,
        true,
        "Delete an asset with its .meta",
        [req("asset", "string", "Asset"), opt("force", "boolean", "Even when referenced"), DRY,]
    ),
    m!("asset.refs", Assets, false, "Assets that reference this asset", [req("asset", "string", "Asset")]),
    m!(
        "asset.deps",
        Assets,
        false,
        "Assets this asset references",
        [req("asset", "string", "Asset"), opt("recursive", "boolean", "Also their dependencies"),]
    ),
    m!("asset.importSettings.get", Assets, false, "Import settings of an asset", [req("asset", "string", "Asset")]),
    m!(
        "asset.importSettings.set",
        Assets,
        true,
        "Change import settings",
        [
            req("asset", "string", "Asset"),
            req("settings", "object", "Keys to merge"),
            opt("replace", "boolean", "Replace the whole object"),
            DRY,
        ]
    ),
    m!(
        "asset.material.set",
        Assets,
        true,
        "Set material properties",
        [
            req("material", "string", "Material"),
            req("props", "object", "Property values"),
            opt("force", "boolean", "Write values the material reads differently"),
            DRY,
        ]
    ),
    m!(
        "asset.material.shader",
        Assets,
        true,
        "Set a material's shader",
        [req("material", "string", "Material"), req("shader", "string", "Standard, Unlit, or a shader asset"), DRY,]
    ),
    m!(
        "asset.exportPackage",
        Assets,
        false,
        "Write assets to a .zenginepackage file",
        [
            req("out", "string", "Output file (absolute path)"),
            req("paths", "array", "Assets or folders"),
            opt("deps", "boolean", "Also their dependencies"),
        ]
    ),
    m!(
        "asset.importPackage",
        Assets,
        true,
        "Import a .zenginepackage file",
        [req("file", "string", "Package file (absolute path)"), DRY]
    ),
    // ------------------------------------------------------------------ project
    // ------------------------------------------------------------------ C# code
    m!(
        "scripts.new",
        Assets,
        true,
        "Create a C# script (or assembly definition) from a template",
        [
            req("name", "string", "Class name (the file name too)"),
            opt(
                "template",
                "string",
                "monobehaviour (default), empty, interface, edit-mode-test, play-mode-test, scriptableobject, assembly-definition, ... or a project template"
            ),
            opt("dir", "string", "Folder (default Assets/Scripts)"),
            DRY,
        ]
    ),
    m!(
        "scripts.compile",
        Scripts,
        false,
        "Compile the C# scripts: every error and warning with file, line and column",
        [
            opt("platform", "string", "editor (default), windows or linux: a player's defines, into Temp/ScriptCheck"),
            opt("strict", "boolean", "Warnings fail too"),
        ]
    ),
    m!(
        "scripts.eval",
        Scripts,
        true,
        "Run a C# snippet in the editor and return its value",
        [req("code", "string", "An expression, or statements whose last line is an expression or that return a value")]
    ),
    m!("cmd.list", Scripts, false, "The project's [CliCommand] methods with their arguments", []),
    m!(
        "cmd.run",
        Scripts,
        true,
        "Run a [CliCommand] method of the project's editor code",
        [req("name", "string", "Command name"), opt("args", "object", "Arguments by name (JSON values)")]
    ),
    m!(
        "test.list",
        Scripts,
        false,
        "The project's tests (id, full name, class, assembly, mode, categories)",
        [
            opt("platform", "string", "edit, play or all (default)"),
            opt("filter", "string", "Only tests whose full name contains this text"),
        ]
    ),
    m!(
        "schema.script",
        Scripts,
        false,
        "JSON Schema of the serialized fields of a C# script class",
        [req("class", "string", "MonoBehaviour or ScriptableObject class (full or short name)")]
    ),
    m!(
        "schema.api",
        Scripts,
        false,
        "Every public type and member of the engine's C# API (and of the project's scripts)",
        [
            opt("projectCode", "boolean", "Also the project's script assemblies"),
            opt("filter", "string", "Only types whose full name contains this text"),
        ]
    ),
    m!("project.info", Settings, false, "Name, versions, scenes, packages, editor state", []),
    m!(
        "project.settings.get",
        Settings,
        false,
        "ProjectSettings.json, or one value by key path",
        [opt("key", "string", "Key path (layers.8)")]
    ),
    m!(
        "project.settings.set",
        Settings,
        true,
        "Set a project setting by key path",
        [
            req("key", "string", "Key path"),
            req("value", "any", "New value"),
            opt("force", "boolean", "Write values the engine reads differently"),
            DRY,
        ]
    ),
];

pub fn find(name: &str) -> Option<&'static Method> {
    static BY_NAME: std::sync::LazyLock<zengine_core::FastMap<&'static str, &'static Method>> =
        std::sync::LazyLock::new(|| METHODS.iter().map(|m| (m.name, m)).collect());
    BY_NAME.get(name).copied()
}

fn type_ok(ty: &str, v: &Json) -> bool {
    match ty {
        "string" => v.is_string(),
        "boolean" => v.is_boolean(),
        "integer" => v.is_i64() || v.is_u64(),
        "object" => v.is_object(),
        "array" => v.is_array(),
        _ => true,
    }
}

/// Unknown or missing parameters and wrong types are `USAGE` errors (`null` counts as absent).
pub fn check_params(m: &Method, params: &Json) -> CliResult<()> {
    let empty = Map::new();
    let obj = params.as_object().unwrap_or(&empty);
    for (k, v) in obj {
        let Some(p) = m.params.iter().find(|p| p.name == k) else {
            let known: Vec<&str> = m.params.iter().map(|p| p.name).collect();
            return Err(CliError::new(
                Kind::Usage,
                format!("{}: unknown parameter '{k}' (known: {})", m.name, known.join(", ")),
            ));
        };
        if !v.is_null() && !type_ok(p.ty, v) {
            return Err(CliError::new(Kind::Usage, format!("{}: '{k}' must be a {} (got {v})", m.name, p.ty)));
        }
    }
    for p in m.params.iter().filter(|p| p.required) {
        if obj.get(p.name).is_none_or(Json::is_null) {
            return Err(CliError::new(Kind::Usage, format!("{}: missing parameter '{}'", m.name, p.name)));
        }
    }
    Ok(())
}

fn scope_name(s: Scope) -> &'static str {
    match s {
        Server => "server",
        Editor => "editor",
        Scene => "scene",
        Assets => "assets",
        Settings => "settings",
        Scripts => "scripts",
        Player => "player",
    }
}

/// `rpc.discover`: OpenRPC-shaped description of every method.
pub fn discover() -> Json {
    let methods: Vec<Json> = METHODS
        .iter()
        .map(|m| {
            let params: Vec<Json> = m
                .params
                .iter()
                .map(|p| {
                    let schema = if p.ty == "any" { json!({}) } else { json!({"type": p.ty}) };
                    json!({"name": p.name, "required": p.required, "description": p.help, "schema": schema})
                })
                .collect();
            json!({
                "name": m.name,
                "summary": m.summary,
                "paramStructure": "by-name",
                "params": params,
                "result": {"name": "result", "schema": {"type": "object", "properties": {"data": {}, "warnings": {"type": "array"}, "human": {"type": "string"}}}},
                "x-scope": scope_name(m.scope),
                "x-mutates": m.mutates,
            })
        })
        .collect();
    json!({
        "openrpc": "1.3.2",
        "info": {"title": "ZEngine control server", "version": env!("CARGO_PKG_VERSION")},
        "methods": methods,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_unique_and_params_checked() {
        for (i, m) in METHODS.iter().enumerate() {
            assert!(METHODS[..i].iter().all(|o| o.name != m.name), "duplicate {}", m.name);
            let ps: Vec<&str> = m.params.iter().map(|p| p.name).collect();
            for (j, p) in ps.iter().enumerate() {
                assert!(!ps[..j].contains(p), "{}: duplicate parameter {p}", m.name);
            }
        }
        let m = find("component.set").unwrap();
        assert!(check_params(m, &json!({"object": "1", "type": "Light", "props": {}})).is_ok());
        assert_eq!(check_params(m, &json!({"object": "1", "type": "Light"})).unwrap_err().kind, Kind::Usage);
        assert!(check_params(m, &json!({"object": "1", "type": "Light", "props": {}, "x": 1})).is_err());
        assert!(check_params(m, &json!({"object": 1, "type": 2, "props": {}})).is_err());
        assert_eq!(discover()["methods"].as_array().unwrap().len(), METHODS.len());
    }
}
