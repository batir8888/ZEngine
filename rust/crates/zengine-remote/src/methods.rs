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
    // ------------------------------------------------------------------ 3D modeling (`model.*`)
    m!(
        "model.new",
        Assets,
        true,
        "Create a new editable .zmodel asset from a base primitive",
        [
            req("path", "string", "Output .zmodel path (Assets/Models/...)"),
            opt("name", "string", "Model name"),
            opt("part", "string", "Initial part name (default: Body)"),
            opt("primitive", "object", "PrimitiveSpec JSON (default: unit cube)"),
            DRY,
        ]
    ),
    m!(
        "model.from_asset",
        Assets,
        true,
        "Import an existing .glb/.gltf/.fbx asset into an editable .zmodel without losing rig, weights, UVs or morphs",
        [
            req("src", "string", "Source model asset path or GUID"),
            req("dst", "string", "Output .zmodel path"),
            opt("quadrangulate", "boolean", "Recover quads from coplanar triangles (default: true)"),
            DRY,
        ]
    ),
    m!(
        "model.build",
        Assets,
        true,
        "Execute a declarative JSON modeling recipe into a .zmodel (plus optional GLB export, check and contact sheet)",
        [
            req("recipe", "any", "Recipe JSON object or path to a recipe .json file"),
            req("out", "string", "Output .zmodel path"),
            opt("exportGlb", "string", "Optional .glb export path"),
            opt("sheet", "string", "Optional contact sheet PNG path"),
            opt("check", "boolean", "Run topology/contact check and include report"),
            opt("history", "boolean", "Track each recipe operation inside the model"),
            DRY,
        ]
    ),
    m!(
        "model.brush",
        Assets,
        true,
        "Browse, create, inspect, preview, export and update texture brushes",
        [
            req("action", "string", "list | create | inspect | import | capture | preview | export | users | update"),
            opt("source", "string", "builtin:<id>, project brush, PNG, matrix or model"),
            opt("opts", "object", "Import, capture or preview settings"),
            opt("out", "string", "Destination .zbrush.json or PNG path"),
            DRY,
        ]
    ),
    m!(
        "model.history",
        Assets,
        true,
        "Inspect, name, undo, redo or switch revisions of a model",
        [
            req("model", "string", "Target .zmodel path or GUID"),
            req("action", "string", "list | show | checkpoint | undo | redo | switch"),
            opt("name", "string", "Checkpoint name"),
            opt("id", "integer", "Revision index"),
            DRY,
        ]
    ),
    m!(
        "model.op",
        Assets,
        true,
        "Apply a single Edit Mode / modeling operation step to a .zmodel",
        [req("model", "string", "Target .zmodel path or GUID"), req("step", "object", "RecipeStep JSON"), DRY,]
    ),
    m!(
        "model.batch",
        Assets,
        true,
        "Apply a batch of modeling steps atomically to a .zmodel",
        [
            req("model", "string", "Target .zmodel path or GUID"),
            req("steps", "any", "JSON array of RecipeStep or path to JSON file"),
            DRY,
        ]
    ),
    m!(
        "model.modifier",
        Assets,
        true,
        "Manage a part's non-destructive modifier stack (add, remove, clear, apply)",
        [
            req("model", "string", "Target .zmodel path or GUID"),
            req("action", "string", "add | remove | clear | apply"),
            opt("part", "string", "Part name (default: first)"),
            opt("modifier", "object", "Modifier JSON (for add)"),
            opt("index", "integer", "Modifier index (for remove)"),
            DRY,
        ]
    ),
    m!(
        "model.sculpt",
        Assets,
        true,
        "Apply a parametric sculpt brush or 3D stroke to a .zmodel part",
        [
            req("model", "string", "Target .zmodel path or GUID"),
            req("sculpt", "object", "SculptOp JSON"),
            opt("part", "string", "Part name"),
            DRY,
        ]
    ),
    m!(
        "model.remesh",
        Assets,
        true,
        "Voxel remesh (SDF + Surface Nets) one or more parts into a clean all-quad watertight base",
        [
            req("model", "string", "Target .zmodel path or GUID"),
            opt("part", "string", "Target part name"),
            opt("mergeParts", "array", "Optional list of part names to fuse via SDF union"),
            opt("voxelSize", "any", "Voxel cell size in meters (default: 0.05)"),
            opt("smoothUnionK", "any", "Smooth union blend radius in meters (default: 0)"),
            opt("smoothIterations", "integer", "Post-remesh Taubin smoothing iterations (default: 2)"),
            opt("projectToSource", "boolean", "Snap result back onto source surface (default: true)"),
            opt("maxGridRes", "integer", "Max voxel resolution per axis (default: 128)"),
            DRY,
        ]
    ),
    m!(
        "model.boolean",
        Assets,
        true,
        "Apply CSG boolean (union, difference, intersection) using another part as cutter",
        [
            req("model", "string", "Target .zmodel path or GUID"),
            req("cutterPart", "string", "Cutter part name"),
            req("mode", "string", "union | difference | intersection"),
            opt("part", "string", "Target part name"),
            opt("quadrangulate", "boolean", "Merge coplanar triangles into quads (default: true)"),
            opt("removeCutter", "boolean", "Remove cutter part after operation"),
            DRY,
        ]
    ),
    m!(
        "model.uv",
        Assets,
        true,
        "UV workflow: auto_seams, unwrap (lscm/box/planar/cylindrical/spherical), pack, or check",
        [
            req("model", "string", "Target .zmodel path or GUID"),
            req("action", "string", "auto_seams | unwrap | pack | check"),
            opt("part", "string", "Part name"),
            opt("method", "string", "Unwrap method: lscm, box, planar_x/y/z, cylindrical_y, spherical"),
            opt("angleDeg", "any", "Auto-seam dihedral angle threshold (default: 60)"),
            opt("marginPx", "integer", "Island margin in pixels (default: 4)"),
            opt("atlasSize", "integer", "Reference atlas resolution (default: 1024)"),
            DRY,
        ]
    ),
    m!(
        "model.bake",
        Assets,
        true,
        "Bake PBR and diagnostic maps from a highpoly source to a lowpoly surface",
        [
            req("model", "string", "Target .zmodel path or GUID"),
            req("lowPart", "string", "Lowpoly target part name (must have UVs)"),
            req("highPart", "string", "Highpoly source part name"),
            opt(
                "maps",
                "array",
                "Maps: albedo, normal, roughness, metallic, emissive, object_normal, ambient_occlusion, curvature, height, thickness, material_id"
            ),
            opt("outDir", "string", "Directory to save baked PNGs + .meta files"),
            opt("stem", "string", "Output filename prefix"),
            opt("width", "integer", "Texture width (default: 512)"),
            opt("height", "integer", "Texture height (default: 512)"),
            opt("cageOffset", "any", "Outward cage offset in meters (default: 0.05)"),
            opt("maxRayDist", "any", "Max inward ray distance (default: 0.25)"),
            opt("paddingPx", "integer", "Edge dilation passes (default: 8)"),
            opt("aoSamples", "integer", "AO/Thickness hemisphere rays per texel (default: 32)"),
            opt("aoRadius", "any", "AO ray radius in meters (default: 0.5)"),
            opt("embed", "boolean", "Embed baked maps inside the .zmodel / GLB material"),
            opt("writeMeta", "boolean", "Write ZEngine .meta importer files (default: true)"),
            DRY,
        ]
    ),
    m!(
        "model.lod",
        Assets,
        true,
        "Generate QEM-decimated LOD parts (Lod(1..N)) for a model part",
        [
            req("model", "string", "Target .zmodel path or GUID"),
            opt("part", "string", "Source part name"),
            opt("ratios", "array", "Triangle ratios per LOD level (default: [0.5, 0.25, 0.1])"),
            DRY,
        ]
    ),
    m!(
        "model.rig",
        Assets,
        true,
        "Skeleton, auto-skinning, weight painting/mirroring and morph target tools",
        [
            req("model", "string", "Target .zmodel path or GUID"),
            req(
                "action",
                "string",
                "template | add_bone | mirror_bones | auto_skin | paint_weight | mirror_weights | split_morph_lr"
            ),
            opt("part", "string", "Target part name"),
            opt("args", "object", "Action-specific arguments"),
            DRY,
        ]
    ),
    m!(
        "model.describe",
        Assets,
        false,
        "Numeric summary of a .zmodel: parts, counts, dimensions, tags, morphs, skeleton",
        [
            req("model", "string", "Target .zmodel path or GUID"),
            opt("evaluated", "boolean", "Describe after evaluating modifiers (default: true)"),
        ]
    ),
    m!("model.schema", Assets, false, "Return the versioned JSON Schema for model recipes", []),
    m!(
        "model.validate_recipe",
        Assets,
        false,
        "Preflight a modeling recipe without writing any assets",
        [req("recipe", "object", "Recipe JSON")]
    ),
    m!(
        "model.explain",
        Assets,
        false,
        "Trace part or face geometry and check issues through the stored recipe",
        [
            req("model", "string", "Source .zmodel path or GUID"),
            req("opts", "object", "Part name, optional face ID or issue code and CheckOpts"),
        ]
    ),
    m!(
        "model.repair",
        Assets,
        true,
        "Preview or apply a bounded repair and compare the two check reports",
        [
            req("model", "string", "Source .zmodel path or GUID"),
            req("repair", "object", "Part, repair type and selection"),
            opt("out", "string", "Comparison PNG path"),
            opt("opts", "object", "SheetOpts for paired views"),
            opt("checks", "object", "CheckOpts for both versions"),
            opt("apply", "boolean", "Write the repaired model (default false)"),
            DRY,
        ]
    ),
    m!(
        "model.calibrate",
        Assets,
        false,
        "Solve a fixed orthographic or perspective camera from model and image correspondences",
        [
            req("model", "string", "Target .zmodel path or GUID"),
            req("opts", "object", "Calibration landmarks, tile size, projection and outlier threshold"),
        ]
    ),
    m!(
        "model.fit",
        Assets,
        true,
        "Compare and fit part silhouettes and landmarks from one or more views",
        [
            req("model", "string", "Target .zmodel path or GUID"),
            req("opts", "object", "Targets, views, reference masks, landmarks and solver settings"),
            opt("out", "string", "Before and after error map PNG"),
            opt("apply", "boolean", "Write accepted model changes (default false)"),
            opt("includeStep", "boolean", "Include the standalone apply_fit step in the report"),
            DRY,
        ]
    ),
    m!(
        "model.inspect",
        Assets,
        false,
        "Inspect editable topology, adjacent faces, edge loops and possible operations",
        [
            req("model", "string", "Target .zmodel path or GUID"),
            opt("part", "string", "Target part name"),
            opt("opts", "object", "Face selector, focus edge, symmetry query, offset and page limit"),
        ]
    ),
    m!(
        "model.measure",
        Assets,
        false,
        "Measure assembly geometry and return values, units and locations",
        [
            req("model", "string", "Target .zmodel path or GUID"),
            req("measures", "array", "Array of measurement requests"),
            opt("evaluated", "boolean", "Apply modifiers (default true)"),
        ]
    ),
    m!(
        "model.diff",
        Assets,
        false,
        "Compare geometry by part with an optional PNG displacement map",
        [
            req("model", "string", "First .zmodel path or GUID"),
            req("other", "string", "Second .zmodel path or GUID"),
            opt("out", "string", "Side-by-side PNG path"),
            opt("scaleM", "number", "Heatmap upper bound in metres"),
            opt("opts", "object", "SheetOpts JSON"),
        ]
    ),
    m!(
        "model.preview",
        Assets,
        false,
        "Render proposed operations and check the result without writing the model",
        [
            req("model", "string", "Source .zmodel path or GUID"),
            req("steps", "array", "Recipe operations"),
            req("out", "string", "Side-by-side PNG path"),
            opt("opts", "object", "SheetOpts JSON"),
            opt("checks", "object", "CheckOpts JSON"),
        ]
    ),
    m!(
        "model.check",
        Assets,
        false,
        "Check topology, static and animated contacts, pose deviation, budgets and per-LOD performance",
        [
            req("model", "string", "Target .zmodel path or GUID"),
            opt("part", "string", "Check a single part instead of the whole assembly"),
            opt("opts", "object", "CheckOpts JSON with optional assembly-wide motion, deviation and profile"),
        ]
    ),
    m!(
        "model.sheet",
        Assets,
        false,
        "Render a fast CPU multi-view contact sheet PNG (clay/wireframe/normals/uv/weights + refs + focus + highlight)",
        [
            req("model", "string", "Target .zmodel path or GUID"),
            req("out", "string", "Output PNG path"),
            opt("opts", "object", "SheetOpts JSON"),
        ]
    ),
    m!(
        "model.export",
        Assets,
        true,
        "Export an evaluated .zmodel into GLB or one embedded material map into PNG",
        [
            req("model", "string", "Source .zmodel path or GUID"),
            req("out", "string", "Output GLB or PNG path"),
            opt("map", "string", "albedo, normal, roughness, metallic, occlusion, emissive or height"),
            opt("material", "integer", "Material slot, default 0"),
            DRY,
        ]
    ),
    m!(
        "model.pack",
        Assets,
        true,
        "Pack a multi-part .zmodel into a target draw-call and texture-atlas budget (.zmodel or .glb)",
        [
            req("model", "string", "Source .zmodel path or GUID"),
            req("out", "string", "Output .zmodel or .glb path"),
            opt("opts", "object", "PackOpts JSON"),
            DRY,
        ]
    ),
    m!(
        "model.optimize",
        Assets,
        true,
        "Optimize a .zmodel for polygon, texture, and geometric-error budgets (.zmodel or .glb)",
        [
            req("model", "string", "Source .zmodel path or GUID"),
            req("out", "string", "Output .zmodel or .glb path"),
            opt("opts", "object", "OptimizeOpts JSON"),
            DRY,
        ]
    ),
    m!(
        "model.pbr_sheet",
        Editor,
        false,
        "Render one to eight views of a pose, animation or cloth simulation with the live GPU renderer",
        [
            req("model", "string", "Target .zmodel/.glb/.fbx path or GUID"),
            req("out", "string", "Output PNG path"),
            opt("tileSize", "integer", "Tile resolution in pixels (default: 512)"),
            opt(
                "opts",
                "object",
                "Sheet views, focus, pose, clip, time, controls, morph_weights, simulate and shadows"
            ),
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
